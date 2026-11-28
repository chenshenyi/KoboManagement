//! 備份、寫入、還原的測試

use std::fmt::Write as _;

use super::*;

#[test]
fn write_backs_up_then_restore_gives_identical_bytes() {
    let setup = Setup::new(&epub3(&[]));
    let original = fs::read(setup.path()).unwrap();
    let plan = setup.plan().unwrap();
    let backup = apply_book_with(&setup.writer(&[]), &plan).unwrap();
    assert_eq!(fs::read(&backup).unwrap(), original);
    assert_eq!(fs::metadata(&backup).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(fs::read(setup.path()).unwrap(), plan.rewritten);
    assert!(!staging_path(&setup.path()).exists());
    assert_eq!(setup.backup_files(), (Some(backup.clone()), Vec::new()), "第一次寫入：原書檔備份，沒有中間版本");

    let restorable = restorable_backup(&setup.volume(), &setup.backups(), &setup.book).unwrap();
    assert_eq!(restorable.path, backup);
    let restore = plan_book_restore(&setup.volume(), &setup.backups(), &setup.book).unwrap();
    setup.writer(&[]).restore(&restore.original, &restore.path).unwrap();
    assert_eq!(fs::read(setup.path()).unwrap(), original, "還原後逐位元組相同");
    assert!(restorable_backup(&setup.volume(), &setup.backups(), &setup.book).is_none(), "還原後不能再還原");
    assert_eq!(fs::read(&backup).unwrap(), original, "原書檔備份留著");
}

#[test]
fn failures_before_rename_leave_book_untouched_and_no_backup() {
    let setup = Setup::new(&epub3(&[]));
    let original = fs::read(setup.path()).unwrap();
    let plan = setup.plan().unwrap();
    let problem = apply_book_with(&setup.writer(&[FaultPoint::BeforeRename]), &plan).unwrap_err();
    assert!(matches!(problem, Problem::Fatal(_)), "{problem:?}");
    assert!(problem.message().contains(store::UNCHANGED));
    assert_eq!(fs::read(setup.path()).unwrap(), original);
    assert!(!staging_path(&setup.path()).exists());
    assert_eq!(setup.backup_files(), (None, Vec::new()));
    assert!(!setup.directory().join("written.sha256").exists(), "寫入紀錄也撤回");
}

#[test]
fn failures_after_rename_put_the_original_back() {
    for fault in [FaultPoint::AfterRename, FaultPoint::Verify] {
        let setup = Setup::new(&epub3(&[]));
        let original = fs::read(setup.path()).unwrap();
        let plan = setup.plan().unwrap();
        let problem = apply_book_with(&setup.writer(&[fault]), &plan).unwrap_err();
        assert!(matches!(problem, Problem::Restored(_)), "{fault:?}：{problem:?}");
        assert_eq!(fs::read(setup.path()).unwrap(), original, "{fault:?}");
        assert_eq!(setup.backup_files(), (None, Vec::new()), "{fault:?}：換回成功就刪掉這次的備份");
    }
}

#[test]
fn restored_failure_leaves_no_trace_that_counts_as_ours() {
    let setup = Setup::new(&epub3(&[]));
    let original = fs::read(setup.path()).unwrap();
    apply_book_with(&setup.writer(&[]), &setup.plan_in(10)).unwrap();
    let first = fs::read(setup.path()).unwrap();
    // 第二次改寫失敗但成功換回：不留中間版本，written.sha256 也回到第一次的
    let problem = apply_book_with(&setup.writer(&[FaultPoint::Verify]), &setup.plan_in(60)).unwrap_err();
    assert!(matches!(problem, Problem::Restored(_)), "{problem:?}");
    assert_eq!(fs::read(setup.path()).unwrap(), first);
    let (kept, intermediates) = setup.backup_files();
    assert_eq!(intermediates, Vec::<PathBuf>::new());
    assert_eq!(fs::read(kept.unwrap()).unwrap(), original);
    // Kobo 上的書被換成第一次寫的那份以外的檔：仍然不算我們寫的
    fs::write(setup.path(), epub2()).unwrap();
    assert!(restorable_backup(&setup.volume(), &setup.backups(), &setup.book).is_none());
}

#[test]
fn failed_put_back_keeps_backup_and_gives_manual_steps() {
    let setup = Setup::new(&epub3(&[]));
    let original = fs::read(setup.path()).unwrap();
    let plan = setup.plan().unwrap();
    let problem = apply_book_with(&setup.writer(&[FaultPoint::Verify, FaultPoint::Restore]), &plan).unwrap_err();
    assert!(matches!(problem, Problem::RestoreFailed(_)), "{problem:?}");
    let (_, backups) = setup.backup_files();
    assert_eq!(backups.len(), 1);
    assert_eq!(fs::read(&backups[0]).unwrap(), original);
    let message = problem.message();
    assert!(message.contains(&format!("cp '{}'", backups[0].display())), "{message}");
    assert!(message.contains("「退出」") && !message.contains("Finder"), "{message}");
}

#[test]
fn stale_or_interrupted_books_are_refused() {
    let setup = Setup::new(&epub3(&[]));
    let plan = setup.plan().unwrap();
    fs::write(staging_path(&setup.path()), b"partial").unwrap();
    let interrupted = apply_book_with(&setup.writer(&[]), &plan).unwrap_err();
    assert!(matches!(interrupted, Problem::Refused(_)) && interrupted.message().contains("中斷"), "{interrupted:?}");
    fs::remove_file(staging_path(&setup.path())).unwrap();

    fs::write(setup.path(), epub2()).unwrap();
    let stale = apply_book_with(&setup.writer(&[]), &plan).unwrap_err();
    assert!(matches!(stale, Problem::Refused(_)) && stale.message().contains("預覽之後"), "{stale:?}");
    assert_eq!(fs::read(setup.path()).unwrap(), epub2());
    assert_eq!(setup.backup_files(), (None, Vec::new()));
}

#[test]
fn restore_refuses_when_book_was_replaced_since() {
    let setup = Setup::new(&epub3(&[]));
    apply_book_with(&setup.writer(&[]), &setup.plan().unwrap()).unwrap();
    fs::write(setup.path(), epub2()).unwrap();
    let problem = plan_book_restore(&setup.volume(), &setup.backups(), &setup.book).unwrap_err();
    assert!(matches!(problem, Problem::Refused(_)) && problem.message().contains("不是這個工具"), "{problem:?}");
    assert_eq!(fs::read(setup.path()).unwrap(), epub2());
}

#[test]
fn original_is_kept_forever_and_restore_goes_back_to_it() {
    let setup = Setup::new(&epub3(&[]));
    let original = fs::read(setup.path()).unwrap();
    for red in [10, 60, 110, 160, 210] {
        apply_book_with(&setup.writer(&[]), &setup.plan_in(red)).unwrap();
    }
    let (kept, intermediates) = setup.backup_files();
    assert_eq!(fs::read(kept.unwrap()).unwrap(), original, "最初的原書檔不參與輪替");
    assert_eq!(intermediates.len(), BOOK_BACKUPS_KEPT, "中間版本只留 3 份");
    assert!(intermediates.iter().all(|path| fs::read(path).unwrap() != original));
    let restore = plan_book_restore(&setup.volume(), &setup.backups(), &setup.book).unwrap();
    setup.writer(&[]).restore(&restore.original, &restore.path).unwrap();
    assert_eq!(fs::read(setup.path()).unwrap(), original, "直接回到最初的原書檔");
}

#[test]
fn replaced_book_becomes_the_new_original() {
    let setup = Setup::new(&epub3(&[]));
    let first = fs::read(setup.path()).unwrap();
    apply_book_with(&setup.writer(&[]), &setup.plan().unwrap()).unwrap();
    // Kobo 上的書被換成別的檔（例：Drive 重新下載）之後再改寫
    fs::write(setup.path(), epub2()).unwrap();
    apply_book_with(&setup.writer(&[]), &setup.plan().unwrap()).unwrap();
    let (kept, intermediates) = setup.backup_files();
    assert_eq!(fs::read(kept.unwrap()).unwrap(), epub2(), "換過的書檔成為新的原書檔");
    assert_eq!(intermediates, Vec::<PathBuf>::new());
    let former: Vec<_> = fs::read_dir(setup.directory())
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with("former-original-") && !name.ends_with(".sha256"))
        .map(|name| fs::read(setup.directory().join(name)).unwrap())
        .collect();
    assert_eq!(former, [first], "舊的原書檔另存、永遠保留（不參與輪替）");
}

#[test]
fn killed_mid_write_does_not_demote_the_original() {
    let setup = Setup::new(&epub3(&[]));
    let original = fs::read(setup.path()).unwrap();
    apply_book_with(&setup.writer(&[]), &setup.plan_in(10)).unwrap();
    // 第二次改寫在換檔前被強制結束：中間版本與新的 written.sha256 已寫好，Kobo 上還是第一次寫的版本
    let first_written = fs::read(setup.path()).unwrap();
    let interrupted = setup.directory().join("book-20261125-050000.epub");
    fs::write(&interrupted, &first_written).unwrap();
    let hex = |bytes: &[u8]| {
        content_digest(bytes).iter().fold(String::new(), |mut text, byte| {
            write!(text, "{byte:02x}").unwrap();
            text
        })
    };
    fs::write(setup.directory().join("book-20261125-050000.epub.sha256"), hex(&first_written)).unwrap();
    fs::write(setup.directory().join("written.sha256"), hex(&setup.plan_in(60).rewritten)).unwrap();
    for red in [110, 160, 210, 230] {
        apply_book_with(&setup.writer(&[]), &setup.plan_in(red)).unwrap();
    }
    let (kept, _) = setup.backup_files();
    assert_eq!(fs::read(kept.unwrap()).unwrap(), original, "真正的原書檔沒被降級、沒被輪替掉");
    let restore = plan_book_restore(&setup.volume(), &setup.backups(), &setup.book).unwrap();
    setup.writer(&[]).restore(&restore.original, &restore.path).unwrap();
    assert_eq!(fs::read(setup.path()).unwrap(), original);
}

#[test]
fn corrupted_original_is_refused() {
    let setup = Setup::new(&epub3(&[]));
    let backup = apply_book_with(&setup.writer(&[]), &setup.plan().unwrap()).unwrap();
    let written = fs::read(setup.path()).unwrap();
    fs::write(&backup, b"corrupted").unwrap();
    let restore = plan_book_restore(&setup.volume(), &setup.backups(), &setup.book).unwrap();
    let problem = setup.writer(&[]).restore(&restore.original, &restore.path).unwrap_err();
    assert!(matches!(problem, Problem::Refused(_)) && problem.message().contains("損壞"), "{problem:?}");
    assert_eq!(fs::read(setup.path()).unwrap(), written);
}

#[test]
fn backup_directory_is_per_book() {
    let root = Path::new("/backups");
    assert_ne!(book_backup_directory(root, CONTENT_ID), book_backup_directory(root, DRIVE_ID));
    assert!(book_backup_directory(root, CONTENT_ID).starts_with("/backups/books"));
    assert_eq!(RELATIVE, relative_path(CONTENT_ID).unwrap());
}
