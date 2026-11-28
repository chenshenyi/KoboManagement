use std::collections::BTreeSet;
use std::iter;

use super::*;
use crate::problem::EXIT_USAGE;

fn parse(argv: &[&str]) -> Result<Args, Problem> {
    match parse_args(iter::once("kobo").chain(argv.iter().copied())) {
        Ok((parsed, _)) => parsed,
        Err(error) => Err(Problem::Usage(error.to_string())),
    }
}

#[test]
fn rejects_shelf_with_slash() {
    assert!(parse(&["import", "a.epub", "--shelf", "a/b"]).is_err_and(|problem| problem.message().contains("--shelf")));
}

#[test]
fn defaults_to_dry_run() {
    assert_eq!(parse(&["shelve"]), Ok(Args::Shelve { volume: PathBuf::from(DEFAULT_VOLUME), apply: false }));
}

#[test]
fn move_kinds() {
    for (options, shelf, kind) in [
        (&["--to", "美術社"][..], "美術社", MoveKind::Move),
        (&["--to", "美術社", "--keep"][..], "美術社", MoveKind::Add),
        (&["--remove-from", "老友會"][..], "老友會", MoveKind::Remove),
    ] {
        let argv: Vec<&str> = ["move", "Arcadia"].into_iter().chain(options.iter().copied()).collect();
        match parse(&argv) {
            Ok(Args::Move { books, shelf: parsed_shelf, kind: parsed_kind, .. }) => {
                assert_eq!((books, parsed_shelf.as_str(), parsed_kind), (vec!["Arcadia".to_owned()], shelf, kind));
            }
            other => panic!("{options:?} → {other:?}"),
        }
    }
}

#[test]
fn no_command_opens_window() {
    assert_eq!(parse(&[]), Ok(Args::Gui { volume: PathBuf::from(DEFAULT_VOLUME), tab: Tab::Overview }));
}

#[test]
fn reading_log_output_is_optional() {
    let volume = PathBuf::from(DEFAULT_VOLUME);
    assert_eq!(parse(&["reading-log"]), Ok(Args::ReadingLog { volume: volume.clone(), output: None }));
    assert_eq!(
        parse(&["reading-log", "--output", "log.md"]),
        Ok(Args::ReadingLog { volume, output: Some(PathBuf::from("log.md")) })
    );
}

#[test]
fn managed_folders() {
    let volume = PathBuf::from(DEFAULT_VOLUME);
    assert_eq!(
        parse(&["fonts", "add", "a.ttf", "--keep-both"]),
        Ok(Args::Managed {
            volume: volume.clone(),
            folder: Folder::Fonts,
            action: ManagedAction::Add { files: vec![PathBuf::from("a.ttf")], keep_both: true },
            apply: false,
        })
    );
    assert_eq!(
        parse(&["screensaver", "remove", "a.png", "--apply"]),
        Ok(Args::Managed {
            volume,
            folder: Folder::Screensaver,
            action: ManagedAction::Remove { names: vec!["a.png".to_owned()] },
            apply: true,
        })
    );
    assert!(parse(&["fonts"]).is_err());
}

#[test]
fn keep_needs_to() {
    let parsed = parse(&["move", "Arcadia", "--remove-from", "老友會", "--keep"]);
    assert!(parsed.is_err_and(|problem| problem.message().contains("--keep")));
}

#[test]
fn move_needs_a_target() {
    assert!(parse(&["move", "Arcadia"]).is_err());
    assert!(parse(&["move", "Arcadia", "--to", "a", "--remove-from", "b"]).is_err());
}

#[test]
fn rename_batch_operations() {
    use crate::cli::batch::{BatchOperation, BatchSource};
    use crate::edits::batch::Edit;
    let template = |argv: &[&str]| match parse(argv) {
        Ok(Args::RenameBatch(batch)) => batch.operation,
        other => panic!("{argv:?} → {other:?}"),
    };
    assert!(matches!(
        template(&["rename-batch", "A", "B", "--template", "{#} {title}", "--start", "0"]),
        BatchOperation::Edit { source: BatchSource::Books(books), edit: Edit::Template { start: 0, .. } } if books == ["A", "B"]
    ));
    assert!(matches!(
        template(&["rename-batch", "--order-file", "o.csv", "--replace", "a", "--with", ""]),
        BatchOperation::Edit { source: BatchSource::OrderFile(_), edit: Edit::Replace { leading_only: false, .. } }
    ));
    assert_eq!(
        template(&["rename-batch", "--from-csv", "t.csv", "--reverse"]),
        BatchOperation::Table { path: PathBuf::from("t.csv"), reverse: true }
    );
}

#[test]
fn rename_batch_usage_errors() {
    for (argv, needle) in [
        (&["rename-batch", "A", "--template", "{#} {Title}"][..], "{Title}"),
        (&["rename-batch", "A", "--replace", "", "--with", "x"][..], "不能是空的"),
        (&["rename-batch", "A", "--strip-prefix", ""][..], "不能是空的"),
        (&["rename-batch", "A"][..], "--template"),
        (&["rename-batch", "A", "--template", "{#}", "--strip-prefix", "x"][..], "cannot be used"),
        (&["rename-batch", "A", "--from-csv", "t.csv"][..], "cannot be used"),
        (&["rename-batch", "--template", "{#} {title}"][..], "required"),
        (&["rename-batch", "A", "--replace", "x"][..], "--with"),
        (&["rename-batch", "A", "--strip-prefix", "x", "--start", "2"][..], "--start 只能搭配 --template"),
        (&["rename-batch", "A", "--template", "{#}", "--reverse"][..], "--reverse 只能搭配 --from-csv"),
        (&["rename-batch", "A", "--template", "{#}", "--overwrite-csv"][..], "--save-csv"),
        (&["rename-batch", "A", "--template", "{#}", "--start", "-1"][..], "-1"),
    ] {
        let error = parse(argv).err().map_or_default(|problem| problem.message().to_owned());
        assert!(error.contains(needle), "{argv:?} → {error}");
    }
}

fn metadata(argv: &[&str]) -> MetaArgs {
    match parse(argv) {
        Ok(Args::Metadata(metadata)) => *metadata,
        other => panic!("{argv:?} → {other:?}"),
    }
}

#[test]
fn edit_meta_normalizes_and_collects_fields() {
    use crate::edits::metadata::{Expectation, Field, FieldEdit, MetaEdit, SeriesEdit};
    let parsed = metadata(&[
        "edit-meta",
        "甲",
        "乙",
        "--author",
        " 王大明 ",
        "--language",
        "zh_tw",
        "--clear",
        "publisher",
        "--series",
        "星際",
        "--expect",
        "author=林小雨",
    ]);
    assert_eq!(parsed.books, ["甲", "乙"]);
    assert_eq!(
        parsed.edit,
        MetaEdit {
            attribution: FieldEdit::Set("王大明".to_owned()),
            publisher: FieldEdit::Clear,
            language: FieldEdit::Set("zh-TW".to_owned()),
            series: SeriesEdit::Set { name: "星際".to_owned(), number: None },
            ..MetaEdit::default()
        }
    );
    assert_eq!(parsed.expectations, [Expectation { field: Field::Attribution, value: "林小雨".to_owned() }]);
    assert!(!parsed.apply);
}

#[test]
fn edit_meta_usage_errors() {
    for (argv, expected) in [
        (&["edit-meta", "甲"][..], "沒有指定要改的欄位"),
        (&["edit-meta", "甲", "--isbn", "978-986-479-628-5"][..], "檢查碼"),
        (&["edit-meta", "甲", "--language", "中文"][..], "語言代碼"),
        (&["edit-meta", "甲", "--author", "甲", "--clear", "author"][..], "不能同時用"),
        (&["edit-meta", "甲", "--series-number", "2"][..], "--series"),
        (&["edit-meta", "甲", "--title", "甲", "--expect", "作者=乙"][..], "不認得的欄位"),
        (&["edit-meta", "甲", "--clear", "title"][..], "title"),
    ] {
        let problem = parse(argv).unwrap_err();
        assert_eq!(problem.exit_code(), EXIT_USAGE, "{argv:?}");
        assert!(problem.message().contains(expected), "{argv:?}: {}", problem.message());
    }
}

#[test]
fn mark_read_and_unread_are_actions() {
    use crate::edits::metadata::ReadAction;
    for (command, action) in [("mark-read", ReadAction::MarkRead), ("mark-unread", ReadAction::MarkUnread)] {
        let parsed = metadata(&[command, "甲", "--apply"]);
        assert_eq!(parsed.edit.read_action, Some(action), "{command}");
        assert!(parsed.apply);
    }
}

#[test]
fn notes_and_words_filters_and_formats() {
    use super::notes::Listed;
    use crate::device::notes::export::ExportFormat;
    use crate::device::reading::AnnotationKind;
    let Ok(Args::Notes(notes)) =
        parse(&["notes", "--kind", "highlight", "--kind", "note", "--format", "anki", "--book", "書"])
    else {
        panic!("notes 解析失敗");
    };
    let kinds = BTreeSet::from([AnnotationKind::Highlight, AnnotationKind::Note]);
    assert_eq!(notes.listed, Listed::Notes { kinds });
    assert_eq!((notes.format, notes.book.as_deref(), notes.output.as_ref()), (ExportFormat::Anki, Some("書"), None));
    let Ok(Args::Notes(words)) = parse(&["words", "--dictionary", "en", "--output", "a.csv", "--overwrite"]) else {
        panic!("words 解析失敗");
    };
    assert_eq!(words.listed, Listed::Words { dictionary: Some("en".to_owned()) });
    assert_eq!((words.format, words.overwrite), (ExportFormat::Markdown, true));
    // --overwrite 要搭配 --output
    assert!(parse(&["notes", "--overwrite"]).is_err());
}

#[test]
fn markups_list_png_or_pdf() {
    use super::notes::MarkupTarget;

    let target = |argv: &[&str]| match parse(argv) {
        Ok(Args::Markups(markups)) => (markups.target.clone(), markups.overwrite),
        other => panic!("{argv:?} 解析失敗：{other:?}"),
    };
    assert_eq!(target(&["markups"]), (MarkupTarget::List, false));
    assert_eq!(target(&["markups", "--png", "folder"]), (MarkupTarget::Png("folder".into()), false));
    assert_eq!(target(&["markups", "--pdf", "a.pdf", "--overwrite"]), (MarkupTarget::Pdf("a.pdf".into()), true));
    // --png 與 --pdf 只能選一個；--overwrite 要搭配其中一個
    assert!(parse(&["markups", "--png", "folder", "--pdf", "a.pdf"]).is_err());
    assert!(parse(&["markups", "--overwrite"]).is_err());
}

#[test]
fn delete_notes_needs_a_selector() {
    assert!(parse(&["delete-notes"]).is_err_and(|problem| problem.message().contains("--id")));
    assert!(parse(&["delete-notes", "--id", "a", "--expect", "abc"]).is_err(), "--expect 要搭配 --apply");
    match parse(&["delete-notes", "--id", "a", "--kind", "note", "--apply", "--expect", "abc"]) {
        Ok(Args::Delete(args)) => {
            assert!(args.apply);
            assert_eq!(args.expect.as_deref(), Some("abc"));
            assert!(matches!(&args.selection, notes::deleting::Selection::Notes { ids, .. } if ids == &["a"]));
        }
        other => panic!("{other:?}"),
    }
    assert!(parse(&["delete-words"]).is_err(), "要指定單字");
    assert!(
        parse(&["delete-notes", "--book", "書", "--apply"])
            .is_err_and(|problem| problem.message().contains("--expect"))
    );
    assert!(parse(&["delete-notes", "--book", "書"]).is_ok(), "dry-run 不用確認碼");
    assert!(parse(&["delete-notes", "--id", "a", "--apply"]).is_ok(), "只用 --id 時不用確認碼");
}
