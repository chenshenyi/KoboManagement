"""rename-batch 的黑箱案例：樣板編號、取代、去前綴、順序檔、對照表與全有或全無。"""

import sqlite3
from collections.abc import Sequence
from typing import Final

import fixture as fx
from cases import OK, REFUSED, USAGE, dry_then_apply, expect_failure, require_no_sidecars, require_written
from harness import Case, Change, Checks, Environment, Tables, changed

SERIES_TEMPLATE: Final = "系列-{#} {title}"
TITLE_SQL: Final = "select Title from content where ContentID = ?"
NO_CHANGE: Final = "沒有需要變更的標題"
SERIES_2: Final = fx.sideloaded("Books/系列/第2冊.epub")
SERIES_10: Final = fx.sideloaded("Books/系列/第10冊.epub")
SERIES_ZEBRA: Final = fx.sideloaded("Books/系列/Zebra.epub")
MANUAL: Final = fx.sideloaded(fx.RENAMEABLE_PDF)
READING: Final = fx.sideloaded(fx.READING_KEPUB)
FOGGY: Final = fx.sideloaded(fx.UNSHELVED_IN_FOLDER)
CSV_HEADER: Final = "ContentID,舊標題,新標題"


def title_of(environment: Environment, content_id: str) -> str:
    rows = environment.query(TITLE_SQL, (content_id,))
    return str(rows[0][0]) if rows else ""


def book_files(environment: Environment) -> dict[str, str]:
    """裝置上書檔的雜湊（改標題不能動到書檔）"""
    files = environment.snapshot().files
    return {key: digest for key, digest in files.items() if key.startswith(("volume/Books", "volume/.kobo/google_drive"))}


def require_titles(environment: Environment, checks: Checks, expected: Sequence[tuple[str, str]]) -> None:
    for content_id, title in expected:
        checks.equal(f"{content_id} 的標題", title_of(environment, content_id), title)


def title_changes(content_ids: Sequence[str]) -> list[Change]:
    return [change for content_id in content_ids for change in changed("content", (content_id,), "Title")]


def batch(*arguments: str) -> tuple[str, ...]:
    return ("rename-batch", *arguments)


# ── 預覽與套用 ────────────────────────────────────────────────


def preview_writes_nothing(environment: Environment, checks: Checks) -> None:
    """預覽不寫入（主檔雜湊不變、不備份），印出每本完整的舊標題→新標題"""
    before = environment.snapshot()
    completed = environment.kobo(*batch("第2冊", "霧港來信", "--template", SERIES_TEMPLATE))
    checks.exit_code(completed, OK)
    checks.unchanged("rename-batch（預覽）", before, environment.snapshot())
    # 霧港來信的標題跟檔名只差一個空白，預覽仍要列出完整的舊標題
    for line in ("  將把「第2冊」改成「系列-01 第2冊」", "  將把「霧港 來信」改成「系列-02 霧港 來信」", "（dry-run）"):
        checks.contains("stdout", completed.stdout, line, completed)


def template_apply(environment: Environment, checks: Checks) -> None:
    """--apply：資料表變化恰好是選中各列的 Title、書檔不變、一份備份；dry-run 與 --apply 的動作清單相同"""
    original = environment.tables()
    files_before = book_files(environment)
    completed = dry_then_apply(environment, checks, batch("第2冊", "第10冊", "Zebra", "--template", SERIES_TEMPLATE))
    require_written(environment, checks, original, completed, title_changes((SERIES_2, SERIES_10, SERIES_ZEBRA)))
    require_titles(
        environment,
        checks,
        ((SERIES_2, "系列-01 第2冊"), (SERIES_10, "系列-02 第10冊"), (SERIES_ZEBRA, "系列-03 Zebra")),
    )
    checks.equal("不改檔名、不動書檔", book_files(environment), files_before)
    checks.contains("stdout", completed.stdout, "--reverse", completed)


def rerun_unchanged_and_reorder(environment: Environment, checks: Checks) -> None:
    """同樣板重跑：無變化、不寫入、不再備份、exit 0；換順序：重新編號並標出移除的舊編號"""
    arguments = batch("第2冊", "第10冊", "--template", SERIES_TEMPLATE, "--apply")
    checks.exit_code(environment.kobo(*arguments), OK)
    before = environment.snapshot()
    again = environment.kobo(*arguments)
    checks.exit_code(again, OK)
    checks.contains("第二次", again.stdout, NO_CHANGE, again)
    checks.unchanged("同樣板重跑", before, environment.snapshot())
    reordered = environment.kobo(*batch("第10冊.epub", "第2冊.epub", "--template", SERIES_TEMPLATE))
    checks.contains(
        "換順序",
        reordered.stdout,
        "  將把「系列-02 第10冊」改成「系列-01 第10冊」（Books/系列/第10冊.epub）［已移除舊編號 02］",
        reordered,
    )


def placeholders_apply(environment: Environment, checks: Checks) -> None:
    """{file}（kepub 整段去掉）、{#:n}、{{ }} 跳脫、--start；不含 {#} 的樣板是純改名"""
    original = environment.tables()
    completed = environment.kobo(
        *batch("星河旅人", "霧港來信", "--template", "{{{#:3}}} {file}", "--start", "0", "--apply")
    )
    require_written(environment, checks, original, completed, title_changes((READING, FOGGY)))
    require_titles(environment, checks, ((READING, "{000} 星河旅人"), (FOGGY, "{001} 霧港來信")))
    renamed = environment.kobo(*batch("測試手冊", "--template", "《{title}》", "--apply"))
    checks.exit_code(renamed, OK)
    require_titles(environment, checks, ((MANUAL, "《Manual Draft》"),))


def unknown_placeholder_refused(environment: Environment, checks: Checks) -> None:
    for template, needle in (("{#} {Title}", "第 5 個字的「{Title}」"), ("{#}{title}", "至少要有一個字")):
        expect_failure(environment, checks, batch("第2冊", "--template", template, "--apply"), (needle,), USAGE)


# ── 全有或全無 ────────────────────────────────────────────────


def store_book_refuses_whole_batch(environment: Environment, checks: Checks) -> None:
    """書城書混入：整批拒絕（exit 1）、一次列出所有問題、不寫入"""
    expect_failure(
        environment,
        checks,
        batch("第2冊", fx.STORE_DOWNLOADED_TITLE, "同名之書", "第2冊.epub", "--template", SERIES_TEMPLATE, "--apply"),
        ("書城", "對到 2 本", "重複列出（第 1 與第 4 個）", "全有或全無", "將把「第2冊」"),
    )


def empty_result_refused(environment: Environment, checks: Checks) -> None:
    """去前綴後是空的：該本列出、整批不寫"""
    expect_failure(
        environment,
        checks,
        batch("測試手冊", "第2冊", "--strip-prefix", fx.RENAMEABLE_TITLE, "--apply"),
        ("「Manual Draft」（Books/測試手冊.pdf）改完是空的標題",),
    )


def duplicate_refused_then_allowed(environment: Environment, checks: Checks) -> None:
    """改完跟書庫裡別的書同名（不分大小寫）：沒有 --allow-duplicates 就拒絕且 DB 不變，有就寫入並警告"""
    arguments = batch("測試手冊", "--replace", fx.RENAMEABLE_TITLE, "--with", "ZEBRA", "--apply")
    expect_failure(environment, checks, arguments, ("跟 Books/系列/Zebra.epub 同名", "--allow-duplicates"))
    original = environment.tables()
    completed = environment.kobo(*arguments, "--allow-duplicates")
    require_written(environment, checks, original, completed, title_changes((MANUAL,)))
    checks.contains("stdout", completed.stdout, "同名警告", completed)
    require_titles(environment, checks, ((MANUAL, "ZEBRA"),))


def replace_leading_only(environment: Environment, checks: Checks) -> None:
    original = environment.tables()
    completed = environment.kobo(*batch("第2冊", "第10冊", "--replace", "第", "--with", "Vol ", "--leading-only", "--apply"))
    require_written(environment, checks, original, completed, title_changes((SERIES_2, SERIES_10)))
    require_titles(environment, checks, ((SERIES_2, "Vol 2冊"), (SERIES_10, "Vol 10冊")))


# ── 順序檔與對照表 ────────────────────────────────────────────


def order_file_apply(environment: Environment, checks: Checks) -> None:
    """--order-file：依 CSV 第一欄（ContentID）的順序編號"""
    order = environment.fixture.home / "order.csv"
    order.write_text(f"ContentID,備註\r\n{SERIES_ZEBRA},z\r\n{SERIES_2},\r\n", encoding="utf-8")
    original = environment.tables()
    completed = environment.kobo(*batch("--order-file", str(order), "--template", "{#:1}. {title}", "--apply"))
    require_written(environment, checks, original, completed, title_changes((SERIES_ZEBRA, SERIES_2)))
    require_titles(environment, checks, ((SERIES_ZEBRA, "1. Zebra"), (SERIES_2, "2. 第2冊")))


def csv_save_reverse_and_stale(environment: Environment, checks: Checks) -> None:
    """預覽存成對照表 → 套用 → --from-csv --reverse 後資料表跟套用前一致；再反向一次時對照表已過期、整批拒絕"""
    table = environment.fixture.home / "rename.csv"
    original: Tables = environment.tables()
    arguments = batch("霧港來信", "測試手冊", "--template", "{title}, {#}", "--save-csv", str(table))
    checks.exit_code(environment.kobo(*arguments), OK)
    text = table.read_bytes().decode("utf-8")
    checks.equal(
        "對照表內容",
        text,
        f'{CSV_HEADER}\r\n{FOGGY},霧港 來信,"霧港 來信, 01"\r\n{MANUAL},Manual Draft,"Manual Draft, 02"\r\n',
    )
    checks.exit_code(environment.kobo(*batch("--from-csv", str(table), "--apply")), OK)
    require_titles(environment, checks, ((FOGGY, "霧港 來信, 01"), (MANUAL, "Manual Draft, 02")))
    reverse = batch("--from-csv", str(table), "--reverse", "--apply")
    checks.exit_code(environment.kobo(*reverse), OK)
    checks.equal("反向套用後資料表跟套用前一致", environment.tables(), original)
    require_no_sidecars(environment, checks)
    expect_failure(environment, checks, reverse, ("對照表已過期",))


def csv_cannot_be_saved_on_kobo(environment: Environment, checks: Checks) -> None:
    target = environment.fixture.volume / "rename.csv"
    expect_failure(
        environment, checks, batch("第2冊", "--template", SERIES_TEMPLATE, "--save-csv", str(target)), ("Kobo",), USAGE
    )


def existing_csv_not_overwritten(environment: Environment, checks: Checks) -> None:
    """對照表已存在：沒有 --overwrite-csv 就拒絕（exit 2）、檔案原封不動；帶了才覆寫"""
    table = environment.fixture.home / "rename.csv"
    table.write_text("上一步的對照表", encoding="utf-8")
    arguments = batch("第2冊", "--template", SERIES_TEMPLATE, "--save-csv", str(table))
    expect_failure(environment, checks, (*arguments, "--apply"), ("已經存在", "--overwrite-csv"), USAGE)
    checks.equal("原本的對照表不應被蓋掉", table.read_text(encoding="utf-8"), "上一步的對照表")
    completed = environment.kobo(*arguments, "--overwrite-csv")
    checks.exit_code(completed, OK)
    checks.contains("覆寫後的對照表", table.read_bytes().decode("utf-8"), CSV_HEADER, completed)


def failed_write_discards_csv(environment: Environment, checks: Checks) -> None:
    """對照表在寫入前存；寫入被拒（資料庫被鎖住）時刪掉它，訊息說明標題沒有改"""
    table = environment.fixture.home / "rename.csv"
    connection = sqlite3.connect(environment.fixture.database, isolation_level=None)
    try:
        connection.execute("begin exclusive")
        completed = environment.kobo(
            *batch("第2冊", "--template", SERIES_TEMPLATE, "--save-csv", str(table), "--apply")
        )
    finally:
        connection.rollback()
        connection.close()
    checks.exit_code(completed, REFUSED)
    checks.contains("stderr", completed.stderr, "已刪掉這次存的對照表", completed)
    checks.require("寫入沒成功時不應留下對照表", not table.exists(), completed.describe())
    checks.equal("標題不變", title_of(environment, SERIES_2), "第2冊")


def null_title_renamed(environment: Environment, checks: Checks) -> None:
    """Title 是 NULL 的書：預覽顯示空標題，交易內的比對也當成空字串，照常寫入"""
    connection = sqlite3.connect(environment.fixture.database)
    try:
        connection.execute("update content set Title = null where ContentID = ?", (FOGGY,))
        connection.commit()
        connection.execute("pragma wal_checkpoint(TRUNCATE)")
    finally:
        connection.close()
    original = environment.tables()
    completed = environment.kobo(*batch("霧港來信.epub", "--template", "{file}", "--apply"))
    require_written(environment, checks, original, completed, title_changes((FOGGY,)))
    checks.contains("stdout", completed.stdout, "已把「」改成「霧港來信」", completed)
    require_titles(environment, checks, ((FOGGY, "霧港來信"),))


BATCH_CASES: Final[Sequence[Case]] = (
    Case("rename-batch：預覽不寫入、列出完整舊標題", preview_writes_nothing),
    Case("rename-batch --apply：只改選中各列的 Title", template_apply),
    Case("rename-batch：同樣板重跑無變化、換順序重新編號", rerun_unchanged_and_reorder),
    Case("rename-batch --apply：{file}、{#:n}、{{ }}、--start、純改名", placeholders_apply),
    Case("rename-batch：未知佔位符與編號貼著標題拒絕", unknown_placeholder_refused),
    Case("rename-batch：書城書混入整批拒絕並列出全部問題", store_book_refuses_whole_batch),
    Case("rename-batch：去前綴後為空拒絕", empty_result_refused),
    Case("rename-batch：同名拒絕、--allow-duplicates 才寫", duplicate_refused_then_allowed),
    Case("rename-batch --apply：--replace --leading-only", replace_leading_only),
    Case("rename-batch --apply：--order-file 決定順序", order_file_apply),
    Case("rename-batch：對照表存檔、套用、反向復原與過期拒絕", csv_save_reverse_and_stale),
    Case("rename-batch：對照表不能存到 Kobo 上", csv_cannot_be_saved_on_kobo),
    Case("rename-batch：對照表已存在時不覆寫，--overwrite-csv 才覆寫", existing_csv_not_overwritten),
    Case("rename-batch：寫入被拒時刪掉這次存的對照表", failed_write_discards_csv),
    Case("rename-batch --apply：Title 是 NULL 的書", null_title_renamed),
)
