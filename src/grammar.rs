use anyhow::Result;
use llguidance::api::TopLevelGrammar;
use llguidance::toktrie::SimpleVob;
use llguidance::{Constraint, ParserFactory, TokenParser};

use crate::memory::Symbol;

pub const LOOKUP_OPEN: &str = "<lookup>";
pub const LOOKUP_CLOSE: &str = "</lookup>";
pub const UNKNOWN: &str = "UNKNOWN";

const LOOKUP_RULE: &str =
    r#"lookup: "<lookup>" /[\p{L}\p{N}_][\p{L}\p{N}_ .:'\-]{0,95}/ "</lookup>""#;
const SETTINGS: &str = "%llguidance {\"no_forcing\": true}\n";

pub fn required_lookup(query: &str) -> String {
    format!(
        "{SETTINGS}start: {}\n",
        literal(&format!("{LOOKUP_OPEN}{query}{LOOKUP_CLOSE}"))
    )
}

pub fn search() -> String {
    format!("{SETTINGS}start: lookup\n{LOOKUP_RULE}\n")
}

pub struct FinalAnswer {
    // Each group is a required answer line with one or more eligible declarations.
    rows: Vec<Vec<String>>,
}

impl FinalAnswer {
    pub fn new(groups: &[Vec<Symbol>]) -> Self {
        let rows = if groups.iter().any(Vec::is_empty) {
            Vec::new()
        } else {
            groups
                .iter()
                .map(|group| {
                    group
                        .iter()
                        .map(|symbol| {
                            format!(
                                "{} [{}]",
                                display_reference(&symbol.reference()),
                                symbol.id()
                            )
                        })
                        .collect()
                })
                .collect()
        };
        Self { rows }
    }

    pub fn lark(&self, allow_lookup: bool) -> String {
        if self.rows.is_empty() {
            return format!("{SETTINGS}start: {}\n", literal(UNKNOWN));
        }

        use std::fmt::Write;
        let mut grammar = SETTINGS.to_owned();
        if allow_lookup {
            writeln!(grammar, "start: answer | lookup\n{LOOKUP_RULE}").expect("writing to String");
        } else {
            grammar.push_str("start: answer\n");
        }
        let names = (0..self.rows.len())
            .map(|index| format!("row_{index}"))
            .collect::<Vec<_>>();
        writeln!(grammar, "answer: {}", names.join(" \"\\n\" ")).expect("writing to String");
        for (name, group) in names.iter().zip(&self.rows) {
            let alternatives = group.iter().map(|row| literal(row)).collect::<Vec<_>>();
            writeln!(grammar, "{name}: {}", alternatives.join(" | ")).expect("writing to String");
        }
        grammar
    }

    pub fn accepts(&self, mut output: &str) -> bool {
        if self.rows.is_empty() {
            return output == UNKNOWN;
        }
        for (index, group) in self.rows.iter().enumerate() {
            if index != 0 {
                let Some(rest) = output.strip_prefix('\n') else {
                    return false;
                };
                output = rest;
            }
            let Some(rest) = group.iter().find_map(|row| output.strip_prefix(row)) else {
                return false;
            };
            output = rest;
        }
        output.is_empty()
    }
}

fn display_reference(text: &str) -> String {
    // Preserve multiline declarations. Escape display controls and source-authored citation
    // lookalikes so the only terminal citation syntax is the suffix we append.
    let mut display = String::with_capacity(text.len());
    for c in text.chars() {
        if (c.is_control() && !matches!(c, '\n' | '\t'))
            || matches!(c, '\u{061c}' | '\u{200e}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        {
            display.extend(c.escape_default());
        } else {
            display.push(c);
        }
    }
    display.replace("[sym_", r"\u{5b}sym_")
}

fn literal(text: &str) -> String {
    serde_json::to_string(text).expect("serializing a string")
}

pub fn constraint(factory: &ParserFactory, grammar: String) -> Result<Constraint> {
    let parser: TokenParser = factory.create_parser(TopLevelGrammar::from_lark(grammar))?;
    let mut constraint = Constraint::new(parser);
    constraint.start_without_prompt();
    Ok(constraint)
}

pub fn masked_argmax(logits: &[f32], mask: &SimpleVob) -> Option<u32> {
    // Greedy sampling over the mask is equivalent to setting disallowed logits to -infinity.
    let mut best: Option<(f32, usize)> = None;
    mask.iter_set_entries(|index| {
        if let Some(&value) = logits.get(index) {
            if value.is_finite() && best.is_none_or(|(score, _)| value > score) {
                best = Some((value, index));
            }
        }
    });
    best.map(|(_, index)| index as u32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use llguidance::toktrie::{ApproximateTokEnv, TokEnv, TokRxInfo, TokTrie};
    use std::sync::Arc;

    const EOS: u32 = 128;
    const BAD_ID: u32 = 129;
    const GOOD_ID: u32 = 130;
    const BAD_SIGNATURE: u32 = 131;

    fn factory() -> Result<ParserFactory> {
        let mut tokens = (0..128).map(|byte| vec![byte]).collect::<Vec<_>>();
        tokens.extend([
            b"\xffEOS".to_vec(),
            b"999]".to_vec(),
            b"042]".to_vec(),
            b"hacked: i64".to_vec(),
        ]);
        let env: TokEnv = Arc::new(ApproximateTokEnv::new(TokTrie::from(
            &TokRxInfo::new(tokens.len() as u32, EOS),
            &tokens,
        )));
        ParserFactory::new_simple(&env)
    }

    fn commit_text(constraint: &mut Constraint, text: &str) -> Result<()> {
        for token in text.bytes().map(u32::from) {
            let step = constraint.compute_mask()?;
            assert!(
                step.sample_mask.as_ref().unwrap().is_allowed(token),
                "masked token {token}"
            );
            let committed = constraint.commit_token(Some(token))?;
            assert_eq!(committed.backtrack, 0);
            assert_eq!(committed.ff_tokens, [token]);
        }
        Ok(())
    }

    fn example() -> Symbol {
        Symbol {
            key: 42,
            name: "foo".into(),
            kind: "fn".into(),
            signature: "fn foo(arg: i32) -> i32".into(),
            file: "code.rs".into(),
            start_line: 7,
            end_line: 9,
            docstring: String::new(),
        }
    }

    #[test]
    fn masks_invented_parameters_and_out_of_session_citations() -> Result<()> {
        let grammar = FinalAnswer::new(&[vec![example()]]);
        let mut decoder = constraint(&factory()?, grammar.lark(false))?;
        commit_text(&mut decoder, "fn foo(")?;
        assert!(
            !decoder
                .compute_mask()?
                .sample_mask
                .as_ref()
                .unwrap()
                .is_allowed(BAD_SIGNATURE)
        );
        // compute_mask must be followed by a commit before consuming further output.
        decoder.commit_token(Some(u32::from(b'a')))?;
        commit_text(&mut decoder, "rg: i32) -> i32 (code.rs:7) [sym_")?;
        let step = decoder.compute_mask()?;
        let mask = step.sample_mask.as_ref().unwrap();
        assert!(!mask.is_allowed(BAD_ID));
        assert!(!mask.is_allowed(EOS));
        assert!(mask.is_allowed(GOOD_ID));
        let mut logits = vec![-10.0; 132];
        logits[BAD_ID as usize] = 1_000.0;
        logits[GOOD_ID as usize] = 2.0;
        assert_eq!(masked_argmax(&logits, mask), Some(GOOD_ID));
        decoder.commit_token(Some(GOOD_ID))?;
        assert!(decoder.parser.is_accepting());
        assert!(grammar.accepts("fn foo(arg: i32) -> i32 (code.rs:7) [sym_042]"));
        assert!(!grammar.accepts("fn foo(arg: i32) -> i32 (code.rs:7) [sym_999]"));
        Ok(())
    }

    #[test]
    fn an_empty_session_forces_exact_unknown() -> Result<()> {
        let grammar = FinalAnswer::new(&[]);
        let mut decoder = constraint(&factory()?, grammar.lark(false))?;
        let mask = decoder.compute_mask()?.sample_mask.as_ref().unwrap();
        assert!(mask.is_allowed(u32::from(b'U')));
        assert!(!mask.is_allowed(EOS));
        assert!(!mask.is_allowed(u32::from(b'[')));
        decoder.commit_token(Some(u32::from(b'U')))?;
        commit_text(&mut decoder, "NKNOWN")?;
        assert!(decoder.parser.is_accepting());
        let terminal = decoder.compute_mask()?;
        assert!(terminal.is_stop() || terminal.sample_mask.as_ref().unwrap().is_allowed(EOS));
        assert!(grammar.accepts("UNKNOWN"));
        assert!(!grammar.accepts("UNKNOWN\n"));
        Ok(())
    }

    #[test]
    fn reaches_a_lookup_boundary_without_consuming_following_bytes() -> Result<()> {
        let mut decoder = constraint(&factory()?, search())?;
        commit_text(&mut decoder, "<lookup>triangle area</lookup>")?;
        assert!(decoder.parser.is_accepting());
        Ok(())
    }

    #[test]
    fn preserves_multiline_declarations_and_neutralizes_fake_citation_text() -> Result<()> {
        let mut symbol = example();
        symbol.signature = "fn foo(\n    text: &str = \"[sym_999]\",\n)".into();
        let grammar = FinalAnswer::new(&[vec![symbol]]);
        let answer = "fn foo(\n    text: &str = \"\\u{5b}sym_999]\",\n) (code.rs:7) [sym_042]";
        let mut decoder = constraint(&factory()?, grammar.lark(false))?;
        commit_text(&mut decoder, answer)?;
        assert!(decoder.parser.is_accepting());
        assert!(grammar.accepts(answer));
        Ok(())
    }
}
