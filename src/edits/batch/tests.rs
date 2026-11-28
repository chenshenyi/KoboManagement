use super::table::{TableEntry, parse_order, parse_table, table_text};
use super::*;
use crate::fixtures::{NOVEL_EPUB, STORE_ID, TOUR_PDF, make_library, titled};

const MANUAL: &str = "file:///mnt/onboard/Books/手冊.pdf";
const SPARE: &str = "file:///mnt/onboard/Books/備用.epub";

fn library() -> Library {
    Library {
        books: vec![
            titled(TOUR_PDF, "山谷之歌"),
            titled(NOVEL_EPUB, "書海奇航"),
            titled(MANUAL, "Manual Draft"),
            titled(SPARE, "備用"),
            titled(STORE_ID, "書城的書"),
        ],
        ..make_library(&[], &[], &[])
    }
}

fn template(text: &str, start: u64) -> Edit {
    Edit::Template { template: Template::parse(text).unwrap(), start }
}

fn plan_queries(library: &Library, queries: &[&str], edit: &Edit) -> BatchPlan {
    let queries: Vec<String> = queries.iter().map(|query| (*query).to_owned()).collect();
    let (books, problems) = select_by_queries(library, &queries);
    plan_edit(library, &books, problems, edit)
}

fn titles(plan: &BatchPlan) -> Vec<&str> {
    plan.rows.iter().map(|row| row.new_title.as_str()).collect()
}

/// 把計畫寫回書庫（模擬套用後再跑一次）
fn applied(library: &Library, plan: &BatchPlan) -> Library {
    let mut library = library.clone();
    for row in &plan.rows {
        if let Some(book) = library.books.iter_mut().find(|book| book.content_id == row.content_id) {
            book.title.clone_from(&row.new_title);
        }
    }
    library
}

#[test]
fn numbers_in_given_order() {
    let plan = plan_queries(&library(), &["Manual Draft", "書海奇航", "山谷之歌"], &template("春演-{#} {title}", 1));
    assert_eq!(titles(&plan), ["春演-01 Manual Draft", "春演-02 書海奇航", "春演-03 山谷之歌"]);
    assert_eq!(plan.blockers(false), Vec::<String>::new());
}

#[test]
fn start_and_fixed_width() {
    let padded = plan_queries(&library(), &["Manual Draft", "書海奇航"], &template("{#:3}. {title}", 0));
    assert_eq!(titles(&padded), ["000. Manual Draft", "001. 書海奇航"]);
    let too_narrow = plan_queries(&library(), &["Manual Draft", "書海奇航"], &template("{#:1}. {title}", 9));
    assert_eq!(too_narrow.problems, ["{#:1} 放不下最大的編號 10（需要 2 位）"]);
}

#[test]
fn auto_width_follows_largest_number() {
    let plan = plan_queries(&library(), &["Manual Draft", "書海奇航"], &template("{title} ({#})", 99));
    assert_eq!(titles(&plan), ["Manual Draft (099)", "書海奇航 (100)"]);
}

#[test]
fn rerun_is_unchanged_and_reorder_renumbers() {
    let edit = template("春演-{#} {title}", 1);
    let first = plan_queries(&library(), &["Manual Draft", "書海奇航"], &edit);
    let library = applied(&library(), &first);
    let again = plan_queries(&library, &["手冊", "書海奇航"], &edit);
    assert_eq!(again.changes().count(), 0, "{again:?}");
    let reordered = plan_queries(&library, &["書海奇航", "手冊"], &edit);
    assert_eq!(titles(&reordered), ["春演-01 書海奇航", "春演-02 Manual Draft"]);
    assert_eq!(reordered.rows.first().and_then(|row| row.note.as_deref()), Some("已移除舊編號 02"));
}

#[test]
fn title_only_template_changes_nothing_and_file_uses_book_stem() {
    let title_only = plan_queries(&library(), &["Manual Draft", "書海奇航"], &template("{title}", 1));
    assert_eq!(title_only.changes().count(), 0);
    let file_only = plan_queries(&library(), &["Manual Draft", "書海奇航"], &template("{file}", 1));
    assert_eq!(titles(&file_only), ["手冊", "書海奇航"]);
    let numbered_file = plan_queries(&library(), &["Manual Draft"], &template("{#} {file}", 5));
    assert_eq!(titles(&numbered_file), ["05 手冊"]);
}

#[test]
fn replace_is_literal_case_sensitive_and_trimmed() {
    let library = Library { books: vec![titled(MANUAL, "a.b A.b a.b")], ..make_library(&[], &[], &[]) };
    for (edit, expected) in [
        (Edit::replace("a.b", "x", false), "x A.b x"),
        (Edit::replace("a.b", "x", true), "x A.b a.b"),
        (Edit::replace("a.b ", "", true), "A.b a.b"),
        (Edit::replace("A.b", "  ", false), "a.b    a.b"),
        (Edit::replace("zzz", "x", false), "a.b A.b a.b"),
        (Edit::replace(" a.b", "", false), "a.b A.b"),
    ] {
        let edit = edit.unwrap();
        assert_eq!(titles(&plan_queries(&library, &["手冊"], &edit)), [expected], "{edit:?}");
    }
    assert!(Edit::replace("", "x", false).is_err_and(|error| error.contains("不能是空的")));
}

#[test]
fn strip_prefix_and_empty_result_rejected() {
    let library = Library {
        books: vec![titled(MANUAL, "春演-山谷"), titled(SPARE, "春演-"), titled(NOVEL_EPUB, "別的")],
        ..make_library(&[], &[], &[])
    };
    let plan = plan_queries(&library, &["手冊", "備用", "書海奇航"], &Edit::strip_prefix("春演-").unwrap());
    assert_eq!(titles(&plan), ["山谷", "", "別的"]);
    assert_eq!(plan.problems, ["「春演-」（Books/備用.epub）改完是空的標題"]);
    assert!(Edit::strip_prefix("").is_err());
}

#[test]
fn control_characters_rejected() {
    let plan = plan_queries(&library(), &["Manual Draft"], &Edit::replace("Draft", "\u{7}", false).unwrap());
    assert!(plan.problems.iter().any(|problem| problem.contains("控制字元")), "{plan:?}");
}

#[test]
fn every_selection_problem_is_listed() {
    let plan =
        plan_queries(&library(), &["書城的書", "不存在", "Manual Draft", "手冊.pdf"], &template("{#} {title}", 1));
    assert_eq!(plan.problems.len(), 3, "{:?}", plan.problems);
    assert!(plan.problems.first().is_some_and(|problem| problem.contains("書城")));
    assert!(plan.problems.get(1).is_some_and(|problem| problem.contains("找不到")));
    assert!(plan.problems.get(2).is_some_and(|problem| problem.contains("重複列出（第 3 與第 4 個）")));
}

#[test]
fn duplicates_are_case_insensitive_against_whole_library() {
    let plan = plan_queries(&library(), &["Manual Draft"], &Edit::replace("Manual Draft", "書城的書", false).unwrap());
    assert_eq!(plan.duplicates, ["「書城的書」（Books/手冊.pdf）跟 書城的書（書城） 同名"]);
    assert_eq!(plan.blockers(false), plan.duplicates);
    assert_eq!(plan.blockers(true), Vec::<String>::new());
    let sideloaded =
        plan_queries(&library(), &["Manual Draft"], &Edit::replace("Manual Draft", "備用", false).unwrap());
    assert_eq!(sideloaded.duplicates.len(), 1);
    let other_case =
        plan_queries(&library(), &["Manual Draft", "備用"], &Edit::replace("備用", "manual draft", false).unwrap());
    assert_eq!(other_case.duplicates, ["「manual draft」（Books/備用.epub）跟 Books/手冊.pdf 同名"]);
    let both_renamed = plan_queries(&library(), &["Manual Draft", "備用"], &template("{#:1}", 1));
    assert_eq!(both_renamed.duplicates, Vec::<String>::new());
}

#[test]
fn ids_selection_refuses_store_and_unknown() {
    let library = library();
    let ids = [MANUAL, STORE_ID, "file:///mnt/onboard/Books/沒有.pdf"].map(str::to_owned);
    let (books, problems) = select_by_ids(&library, &ids);
    assert_eq!(books.len(), 1);
    assert!(problems.first().is_some_and(|problem| problem.contains("書城")));
    assert!(problems.get(1).is_some_and(|problem| problem.contains("沒有 ContentID")));
}

fn entry(content_id: &str, old_title: &str, new_title: &str) -> TableEntry {
    TableEntry { content_id: content_id.to_owned(), old_title: old_title.to_owned(), new_title: new_title.to_owned() }
}

#[test]
fn table_applies_and_reverses() {
    let entries = [entry(MANUAL, "Manual Draft", "01 手冊"), entry(SPARE, "備用", "備用")];
    let plan = plan_table(&library(), &entries, false);
    assert_eq!(titles(&plan), ["01 手冊", "備用"]);
    assert_eq!(plan.blockers(false), Vec::<String>::new());
    let library = applied(&library(), &plan);
    let reverse = plan_table(&library, &entries, true);
    assert_eq!(titles(&reverse), ["Manual Draft", "備用"]);
    assert_eq!(applied(&library, &reverse), self::library());
}

#[test]
fn table_refuses_stale_missing_store_and_repeated_rows() {
    let entries = [
        entry(MANUAL, "舊的", "新的"),
        entry("file:///mnt/onboard/Books/沒有.pdf", "a", "b"),
        entry(STORE_ID, "書城的書", "b"),
        entry(SPARE, "備用", "c"),
        entry(SPARE, "備用", "d"),
    ];
    let plan = plan_table(&library(), &entries, false);
    assert_eq!(plan.problems.len(), 4, "{:?}", plan.problems);
    assert!(plan.problems.first().is_some_and(|problem| problem.contains("過期")));
    let reverse = plan_table(&library(), &[entry(MANUAL, "Manual Draft", "新的")], true);
    assert!(reverse.problems.first().is_some_and(|problem| problem.contains("對照表上是「新的」")));
}

#[test]
fn preview_shows_full_old_titles_and_notes() {
    // 標題跟檔名只差空白／連字號也照樣列出完整的舊標題
    let library = Library {
        books: vec![
            titled("file:///mnt/onboard/Books/On-Suuri-Sun.pdf", "春演-07 On Suuri Sun"),
            titled(SPARE, "備用"),
        ],
        ..make_library(&[], &[], &[])
    };
    let plan = plan_queries(&library, &["On-Suuri-Sun", "備用"], &template("春演-{#} {title}", 1));
    assert_eq!(
        batch_lines(&plan, false),
        [
            "批次改標題：共 2 本，變更 2 本",
            "  將把「春演-07 On Suuri Sun」改成「春演-01 On Suuri Sun」（Books/On-Suuri-Sun.pdf）［已移除舊編號 07］",
            "  將把「備用」改成「春演-02 備用」（Books/備用.epub）",
        ]
    );
    let unchanged = plan_queries(&library, &["備用"], &template("{title}", 1));
    assert_eq!(batch_lines(&unchanged, true).get(1).map(String::as_str), Some("  不變「備用」（Books/備用.epub）"));
}

#[test]
fn table_text_round_trips() {
    let entries = vec![
        entry(MANUAL, "a,b", "say \"hi\""),
        entry(SPARE, " 前後空白 ", ""),
        entry(NOVEL_EPUB, "第一行\n第二行", "普通"),
    ];
    let text = table_text(&entries);
    assert!(text.starts_with("ContentID,舊標題,新標題\r\n"));
    assert!(text.contains("\"a,b\",\"say \"\"hi\"\"\""));
    assert_eq!(parse_table(&text), Ok(entries.clone()));
    let with_bom_and_lf = format!("\u{feff}{}", text.replace("\r\n", "\n"));
    assert_eq!(parse_table(&with_bom_and_lf), Ok(entries));
    assert_eq!(parse_order(&text), Ok(vec![MANUAL.to_owned(), SPARE.to_owned(), NOVEL_EPUB.to_owned()]));
}

#[test]
fn table_errors_name_the_line() {
    for (text, needle) in [
        ("ContentID,舊標題\r\n", "標題列"),
        ("id,a,b\r\n", "標題列"),
        ("ContentID,舊標題,新標題\r\na,b\r\n", "第 1 筆有 2 欄"),
        ("ContentID,舊標題,新標題\r\na,\"b,c\r\n", "第 2 行的引號沒有結束"),
        ("ContentID,舊標題,新標題\r\na,\"b\"x,c\r\n", "第 2 行：引號結束後"),
        ("ContentID,舊標題,新標題\r\na,b\"c,d\r\n", "第 2 行：沒有引號"),
    ] {
        let error = parse_table(text).err().unwrap_or_default();
        assert!(error.contains(needle), "{text:?} → {error}");
    }
    assert_eq!(parse_order("ContentID\n\nx\ny,舊\n"), Ok(vec!["x".to_owned(), "y".to_owned()]));
}

#[test]
fn changing_template_stacks_on_previous_one() {
    // 已知限制：換樣板重跑不會認得舊樣板，會疊加上去（補救：--from-csv --reverse 或先去前綴）
    let first = plan_queries(&library(), &["Manual Draft"], &template("{#} {title}", 1));
    let library = applied(&library(), &first);
    let second = plan_queries(&library, &["手冊"], &template("春演-{#} {title}", 1));
    assert_eq!(titles(&second), ["春演-01 01 Manual Draft"]);
    assert_eq!(second.rows.first().and_then(|row| row.note.as_deref()), None);
}

#[test]
fn table_trims_new_title_and_reverse_restores_old_exactly() {
    let library = Library { books: vec![titled(MANUAL, " 原本 ")], ..make_library(&[], &[], &[]) };
    let entries = [entry(MANUAL, " 原本 ", "  新的  ")];
    let forward = plan_table(&library, &entries, false);
    assert_eq!(titles(&forward), ["新的"]);
    let changed = applied(&library, &forward);
    let reverse = plan_table(&changed, &entries, true);
    assert_eq!(reverse.problems, Vec::<String>::new());
    assert_eq!(titles(&reverse), [" 原本 "]);
}
