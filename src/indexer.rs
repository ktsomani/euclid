use crate::memory::Symbol;
use anyhow::{Context, Result, bail};
use ignore::WalkBuilder;
use rusqlite::{Connection, params};
use std::fs::{self, File, OpenOptions};
use std::path::Path;
use tantivy::schema::{STORED, STRING, Schema, TEXT};
use tantivy::{Index, doc};
use tree_sitter::{Node, Parser};

const MEMORY_DIR: &str = ".euclid";

pub(crate) fn lock_index(dir: &Path, exclusive: bool) -> Result<File> {
    let lock_path = dir.join("index.lock");
    let file = if exclusive {
        OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .read(true)
            .open(&lock_path)?
    } else {
        File::open(&lock_path).context("no Euclid index found; run euclid index first")?
    };
    if exclusive {
        fs2::FileExt::lock_exclusive(&file)?;
    } else {
        fs2::FileExt::lock_shared(&file)?;
    }
    Ok(file)
}

pub fn index_repo(root: &Path) -> Result<usize> {
    let root = root.canonicalize().context("opening repository")?;
    if !root.is_dir() {
        bail!("repository path must be a directory");
    }
    let mut rust = Parser::new();
    rust.set_language(&tree_sitter_rust::LANGUAGE.into())?;
    let mut python = Parser::new();
    python.set_language(&tree_sitter_python::LANGUAGE.into())?;

    let mut files = Vec::new();
    let mut walker = WalkBuilder::new(&root);
    walker
        .require_git(false)
        .hidden(false)
        .git_global(false)
        .filter_entry(|entry| {
            entry.depth() == 0 || (entry.file_name() != MEMORY_DIR && entry.file_name() != ".git")
        });
    for entry in walker.build() {
        let entry = entry?;
        if entry.file_type().is_some_and(|kind| kind.is_file())
            && matches!(
                entry.path().extension().and_then(|ext| ext.to_str()),
                Some("rs" | "py")
            )
        {
            files.push(entry.into_path());
        }
    }
    files.sort();
    let mut symbols = Vec::new();
    for path in files {
        let is_python = path.extension().is_some_and(|ext| ext == "py");
        let parser = if is_python { &mut python } else { &mut rust };
        let relative = path.strip_prefix(&root)?;
        let file = relative
            .iter()
            .map(|part| part.to_str().context("source path must be valid UTF-8"))
            .collect::<Result<Vec<_>>>()?
            .join("/");
        let source = fs::read_to_string(&path).with_context(|| format!("reading {file}"))?;
        let tree = parser
            .parse(&source, None)
            .context("parser returned no syntax tree")?;
        collect(tree.root_node(), &source, &file, is_python, &mut symbols);
    }

    let dir = root.join(MEMORY_DIR);
    fs::create_dir_all(&dir)?;
    let _lock = lock_index(&dir, true)?;
    let mut conn = Connection::open(dir.join("memory.db"))?;
    let tx = conn.transaction()?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS symbols (
            id INTEGER PRIMARY KEY, name TEXT NOT NULL, kind TEXT NOT NULL,
            signature TEXT NOT NULL, file TEXT NOT NULL, start_line INTEGER NOT NULL,
            end_line INTEGER NOT NULL, docstring TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS symbol_name ON symbols(name);
        CREATE TABLE IF NOT EXISTS index_generation (generation TEXT NOT NULL);
        DELETE FROM symbols;
        DELETE FROM index_generation;",
    )?;

    let search_dir = dir.join("tantivy");
    fs::create_dir_all(&search_dir)?;
    let mut schema = Schema::builder();
    let id = schema.add_u64_field("id", STORED);
    let name = schema.add_text_field("name", TEXT);
    let signature = schema.add_text_field("signature", TEXT);
    let docstring = schema.add_text_field("docstring", TEXT);
    let generation_field = schema.add_text_field("generation", STRING);
    let index = if search_dir.join("meta.json").exists() {
        let index = Index::open_in_dir(&search_dir)?;
        anyhow::ensure!(
            index.schema() == schema.build(),
            "incompatible Euclid search index"
        );
        index
    } else {
        Index::create_in_dir(&search_dir, schema.build())?
    };
    // The marker makes a power loss between the two commits detectable.
    let marker = tempfile::Builder::new()
        .prefix("generation-")
        .tempfile_in(&dir)?;
    let generation = marker
        .path()
        .file_name()
        .context("missing generation name")?
        .to_str()
        .context("invalid generation name")?;
    let mut writer = index.writer_with_num_threads::<tantivy::TantivyDocument>(1, 20_000_000)?;
    writer.delete_all_documents()?;
    writer.add_document(doc!(generation_field => generation))?;
    {
        let mut insert =
            tx.prepare("INSERT INTO symbols VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)")?;
        for (position, symbol) in symbols.iter().enumerate() {
            let key = u64::try_from(position + 1)?;
            insert.execute(params![
                key,
                symbol.name,
                symbol.kind,
                symbol.signature,
                symbol.file,
                symbol.start_line,
                symbol.end_line,
                symbol.docstring
            ])?;
            writer.add_document(doc!(id => key, name => symbol.name.as_str(),
                signature => symbol.signature.as_str(), docstring => symbol.docstring.as_str()))?;
        }
    }
    tx.execute("INSERT INTO index_generation VALUES (?1)", [generation])?;
    writer.commit()?;
    tx.commit()?;
    Ok(symbols.len())
}

fn collect(node: Node<'_>, source: &str, file: &str, python: bool, output: &mut Vec<Symbol>) {
    let kind = match node.kind() {
        "function_item" | "function_signature_item" if !python => {
            if node
                .parent()
                .and_then(|parent| parent.parent())
                .is_some_and(|container| matches!(container.kind(), "impl_item" | "trait_item"))
            {
                Some("method")
            } else {
                Some("fn")
            }
        }
        "function_definition" if python => {
            let mut parent = node.parent();
            if parent.is_some_and(|parent| parent.kind() == "decorated_definition") {
                parent = parent.and_then(|parent| parent.parent());
            }
            if parent
                .and_then(|parent| parent.parent())
                .is_some_and(|container| container.kind() == "class_definition")
            {
                Some("method")
            } else {
                Some("fn")
            }
        }
        "struct_item" if !python => Some("struct"),
        "class_definition" if python => Some("class"),
        _ => None,
    };

    if let Some(kind) = kind {
        if !node.has_error() {
            if let Some(name) = node.child_by_field_name("name") {
                let start = node.start_byte();
                let body = node.child_by_field_name("body");
                let end = if python {
                    let colon = (0..node.child_count())
                        .filter_map(|i| node.child(i))
                        .filter(|child| child.kind() == ":")
                        .next_back();
                    colon.map_or(node.end_byte(), |colon| colon.end_byte())
                } else if node.kind() == "function_item"
                    || body.is_some_and(|b| b.kind() == "field_declaration_list")
                {
                    body.map_or(node.end_byte(), |body| body.start_byte())
                } else {
                    // Tuple-struct fields and any trailing where clause form part of the declaration.
                    node.end_byte()
                };
                output.push(Symbol {
                    key: 0,
                    name: source[name.byte_range()].to_owned(),
                    kind: kind.to_owned(),
                    signature: source[start..end].trim_end().to_owned(),
                    file: file.to_owned(),
                    start_line: node.start_position().row + 1,
                    end_line: node.end_position().row
                        + usize::from(node.end_position().column != 0),
                    docstring: if python {
                        python_doc(body, source)
                    } else {
                        rust_doc(node, source)
                    },
                });
            }
        }
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        collect(child, source, file, python, output);
    }
}

fn python_doc(body: Option<Node<'_>>, source: &str) -> String {
    let Some(statement) = body.and_then(|body| {
        body.named_children(&mut body.walk())
            .find(|child| child.kind() != "comment")
    }) else {
        return String::new();
    };
    statement
        .named_child(0)
        .filter(|value| {
            statement.kind() == "expression_statement"
                && matches!(value.kind(), "string" | "concatenated_string")
                && !value
                    .utf8_text(source.as_bytes())
                    .unwrap_or_default()
                    .split(['\'', '"'])
                    .next()
                    .unwrap_or_default()
                    .to_ascii_lowercase()
                    .contains(['f', 'b'])
        })
        .map_or_else(String::new, |value| source[value.byte_range()].to_owned())
}

fn rust_doc(node: Node<'_>, source: &str) -> String {
    let mut comments = Vec::new();
    let mut sibling = node.prev_named_sibling();
    while let Some(previous) = sibling {
        let text = source[previous.byte_range()].trim_end();
        match previous.kind() {
            "line_comment" if text.starts_with("///") && !text.starts_with("////") => {
                comments.push(text[3..].trim_start());
            }
            "block_comment" if text.starts_with("/**") && !text.starts_with("/***") => {
                comments.push(
                    text.strip_prefix("/**")
                        .and_then(|text| text.strip_suffix("*/"))
                        .unwrap_or_default()
                        .trim(),
                );
            }
            "attribute_item" => {}
            _ => break,
        }
        sibling = previous.prev_named_sibling();
    }
    comments.reverse();
    comments.join("\n")
}
