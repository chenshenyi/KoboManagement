"""edit-meta、mark-read、mark-unread、book-info 的黑箱案例：各欄位寫入、作者連章節、格式檢查、讀音清空、系列、
已讀／未讀、書城書、過期與多選清空。另有匯入時指定書籍資料（暫存在 XDG state，Kobo 匯入後歸櫃時寫進資料庫）。"""

import json
import sqlite3
import zipfile
from collections.abc import Sequence
from typing import Final

import fixture as fx
from cases import FAILED, OK, USAGE, dry_then_apply, expect_failure, golden_case, require_converters, require_written
from harness import Case, Change, Checks, Environment, changed, file_digest

MANUAL: Final = fx.sideloaded(fx.RENAMEABLE_PDF)
READING: Final = fx.sideloaded(fx.READING_KEPUB)
FOGGY: Final = fx.sideloaded(fx.UNSHELVED_IN_FOLDER)
SERIES_2: Final = fx.sideloaded("Books/系列/第2冊.epub")
SERIES_COLUMNS: Final = ("Series", "SeriesID", "SeriesNumber", "SeriesNumberFloat")
ALL_OR_NOTHING: Final = "全有或全無"


def value_of(environment: Environment, content_id: str, column: str) -> object:
    rows = environment.query(f"select {column} from content where ContentID = ?", (content_id,))  # noqa: S608 -- 欄位名稱是案例裡的常數
    return rows[0][0] if rows else None


def require_values(
    environment: Environment, checks: Checks, content_id: str, expected: Sequence[tuple[str, object]]
) -> None:
    for column, value in expected:
        checks.equal(f"{content_id} 的 {column}", value_of(environment, content_id, column), value)


def content_changes(content_id: str, *columns: str) -> list[Change]:
    return changed("content", (content_id,), *columns)


def apply_case(
    environment: Environment, checks: Checks, arguments: tuple[str, ...], expected: Sequence[Change]
) -> str:
    """dry-run 與 --apply 的動作清單一致、資料表變化恰好是 expected、一份備份；回傳 --apply 的 stdout"""
    original = environment.tables()
    completed = dry_then_apply(environment, checks, arguments)
    require_written(environment, checks, original, completed, expected)
    return completed.stdout


# ── 預覽與各欄位 ──────────────────────────────────────────────


def preview_writes_nothing(environment: Environment, checks: Checks) -> None:
    """預覽不寫入，列出舊值→新值與一併清空的讀音"""
    before = environment.snapshot()
    completed = environment.kobo("edit-meta", "測試手冊", "--author", "王大明")
    checks.exit_code(completed, OK)
    checks.unchanged("edit-meta（預覽）", before, environment.snapshot())
    for line in (
        "    將把作者「Draft Author」改成「王大明」［連同 1 個章節列］",
        "    將把作者讀音「どらふと」改成（空）［改作者時一併清空，舊的讀音不再對應］",
        "（dry-run）",
    ):
        checks.contains("stdout", completed.stdout, line, completed)


def every_field_apply(environment: Environment, checks: Checks) -> None:
    """一次改六個第一級欄位：只動書那一列的這六欄，值經過正規化（語言大小寫、ISBN 去連字號、簡介換行）"""
    arguments = (
        "edit-meta", "霧港來信", "--title", "霧港", "--author", "甲", "--publisher", "乙出版", "--description",
        "第一行\r\n第二行", "--language", "zh_tw", "--isbn", "978-0-306-40615-7",
    )  # fmt: skip
    apply_case(
        environment,
        checks,
        arguments,
        content_changes(FOGGY, "Title", "Attribution", "Publisher", "Description", "Language", "ISBN"),
    )
    require_values(
        environment,
        checks,
        FOGGY,
        (
            ("Title", "霧港"),
            ("Attribution", "甲"),
            ("Publisher", "乙出版"),
            ("Description", "第一行\n第二行"),
            ("Language", "zh-TW"),
            ("ISBN", "9780306406157"),
        ),
    )


def author_with_chapters(environment: Environment, checks: Checks) -> None:
    """改作者：書列與章節列一起改，作者讀音清空；標題讀音不動"""
    apply_case(
        environment,
        checks,
        ("edit-meta", "測試手冊", "--author", "王大明"),
        [*content_changes(MANUAL, "Attribution", "attributionKana"), *content_changes(fx.RENAMEABLE_CHAPTER, "Attribution")],
    )
    require_values(environment, checks, MANUAL, (("Attribution", "王大明"), ("attributionKana", None)))
    require_values(environment, checks, fx.RENAMEABLE_CHAPTER, (("Attribution", "王大明"),))


def title_clears_kana(environment: Environment, checks: Checks) -> None:
    """改標題：標題讀音有值就一併清空，預覽標出來"""
    stdout = apply_case(
        environment, checks, ("edit-meta", "測試手冊", "--title", "新手冊"), content_changes(MANUAL, "Title", "titleKana")
    )
    checks.require("預覽標出讀音一併清空", "改標題時一併清空" in stdout, stdout)
    require_values(environment, checks, MANUAL, (("Title", "新手冊"), ("titleKana", None)))


def format_refused(environment: Environment, checks: Checks) -> None:
    """格式不對是用法錯誤（exit 2），一次列出全部問題，Kobo 不變"""
    expect_failure(
        environment,
        checks,
        ("edit-meta", "測試手冊", "--isbn", "978-0-306-40615-8", "--language", "中文", "--series", "星際",
         "--series-number", "第三集", "--apply"),
        ("檢查碼不對（最後一碼應該是 7）", "語言代碼「中文」", "集數「第三集」"),
        USAGE,
    )  # fmt: skip
    expect_failure(environment, checks, ("edit-meta", "測試手冊", "--author", "甲", "--clear", "author"), ("不能同時用",), USAGE)


# ── 系列 ──────────────────────────────────────────────────────


def series_set(environment: Environment, checks: Checks) -> None:
    """加入已有的系列：四欄一起寫，SeriesID 沿用同名系列的 ID，集數存最短寫法"""
    stdout = apply_case(
        environment,
        checks,
        ("edit-meta", "霧港來信", "--series", "星際", "--series-number", "03"),
        content_changes(FOGGY, *SERIES_COLUMNS),
    )
    checks.require("提醒照 Kobo Utilities 的寫法", "照 Kobo Utilities 的寫法改" in stdout, stdout)
    require_values(
        environment,
        checks,
        FOGGY,
        (("Series", "星際"), ("SeriesID", "series-0001"), ("SeriesNumber", "3"), ("SeriesNumberFloat", 3.0)),
    )


def series_clear(environment: Environment, checks: Checks) -> None:
    """清除系列：Series／SeriesID／SeriesNumber 是 NULL、SeriesNumberFloat 0.0"""
    apply_case(environment, checks, ("edit-meta", "第2冊", "--clear", "series"), content_changes(SERIES_2, *SERIES_COLUMNS))
    require_values(
        environment,
        checks,
        SERIES_2,
        (("Series", None), ("SeriesID", None), ("SeriesNumber", None), ("SeriesNumberFloat", 0.0)),
    )


# ── 已讀／未讀 ────────────────────────────────────────────────


def mark_unread(environment: Environment, checks: Checks) -> None:
    """標為未讀：狀態、進度、最後閱讀、閱讀位置、首次閱讀；累計閱讀時間與書籤不動"""
    stdout = apply_case(
        environment,
        checks,
        ("mark-unread", "星河旅人"),
        content_changes(READING, "ReadStatus", "___PercentRead", "DateLastRead", "ChapterIDBookmarked", "FirstTimeReading"),
    )
    checks.require("預覽用看得懂的值", "已把閱讀狀態「閱讀中」改成「未讀」" in stdout, stdout)
    require_values(
        environment,
        checks,
        READING,
        (
            ("ReadStatus", 0),
            ("___PercentRead", 0),
            ("DateLastRead", None),
            ("ChapterIDBookmarked", None),
            ("FirstTimeReading", "true"),
            ("TimeSpentReading", 7530),
        ),
    )


def mark_read(environment: Environment, checks: Checks) -> None:
    """標為已讀（兩本）：只改狀態與首次閱讀，進度保留"""
    apply_case(
        environment,
        checks,
        ("mark-read", "霧港來信", "測試手冊"),
        [*content_changes(FOGGY, "ReadStatus", "FirstTimeReading"), *content_changes(MANUAL, "ReadStatus", "FirstTimeReading")],
    )
    require_values(environment, checks, FOGGY, (("ReadStatus", 2), ("FirstTimeReading", "false"), ("___PercentRead", 0)))


def already_read_writes_nothing(environment: Environment, checks: Checks) -> None:
    """已經是已讀：沒有變更、不寫入、不備份，exit 0"""
    before = environment.snapshot()
    completed = environment.kobo("mark-read", "山居筆記", "--apply")
    checks.exit_code(completed, OK)
    checks.contains("stdout", completed.stdout, "沒有需要變更的項目", completed)
    checks.unchanged("mark-read（已經是已讀）", before, environment.snapshot())


# ── 拒絕 ──────────────────────────────────────────────────────


def store_book_refused(environment: Environment, checks: Checks) -> None:
    """書城書全部唯讀：混進一本就整批不寫"""
    for arguments in (
        ("edit-meta", "霧港來信", fx.STORE_DOWNLOADED_TITLE, "--author", "甲", "--apply"),
        ("mark-read", fx.STORE_DOWNLOADED_TITLE, "--apply"),
    ):
        expect_failure(environment, checks, arguments, ("書城的書，書籍資料會被同步蓋回", ALL_OR_NOTHING))


def stale_refused(environment: Environment, checks: Checks) -> None:
    """--expect 跟目前的值不符：已過期，整批不寫；符合時照常寫入"""
    expect_failure(
        environment,
        checks,
        ("edit-meta", "測試手冊", "星河旅人", "--author", "甲", "--expect", "author=Draft Author", "--apply"),
        ("「星河旅人」的作者目前是「林小雨」，不是指定的「Draft Author」：已過期", ALL_OR_NOTHING),
    )
    apply_case(
        environment,
        checks,
        ("edit-meta", "測試手冊", "--publisher", "新出版社", "--expect", "publisher=測試出版社"),
        content_changes(MANUAL, "Publisher"),
    )


def batch_clear(environment: Environment, checks: Checks) -> None:
    """多選清空作者與出版社：每本都清，章節列的作者跟著清；多選不能改標題"""
    expect_failure(environment, checks, ("edit-meta", "測試手冊", "星河旅人", "--title", "甲", "--apply"), ("標題只能一次改一本",))
    apply_case(
        environment,
        checks,
        ("edit-meta", "測試手冊", "星河旅人", "--clear", "author", "--clear", "publisher"),
        [
            *content_changes(MANUAL, "Attribution", "Publisher", "attributionKana"),
            *content_changes(fx.RENAMEABLE_CHAPTER, "Attribution"),
            *content_changes(READING, "Attribution"),
        ],
    )
    for content_id in (MANUAL, READING, fx.RENAMEABLE_CHAPTER):
        require_values(environment, checks, content_id, (("Attribution", None),))


# ── 匯入時指定書籍資料 ─────────────────────────────────────

PENDING_FILE: Final = "xdg-state/kobo-management/pending-imports.json"
IMPORTED: Final = "file:///mnt/onboard/Books/" + fx.SOURCE_PDF_NAME


def pending_books(environment: Environment) -> dict[str, object]:
    path = environment.fixture.home / PENDING_FILE
    return json.loads(path.read_text(encoding=fx.ENCODING))["books"] if path.is_file() else {}


def simulate_kobo_import(environment: Environment, content_id: str) -> None:
    """Kobo 退出 USB 後匯入：資料庫多一列（複製測試手冊那一列、換 ContentID 與原始標題）"""
    connection = sqlite3.connect(environment.fixture.database)
    try:
        connection.execute("create temp table copied as select * from content where ContentID = ?", (MANUAL,))
        connection.execute("update copied set ContentID = ?, Title = 'Raw Title', Attribution = null", (content_id,))
        connection.execute("insert into content select * from copied")
        connection.commit()
        connection.execute("pragma wal_checkpoint(TRUNCATE)")
    finally:
        connection.close()


def import_info_written_at_shelve(environment: Environment, checks: Checks) -> None:
    """匯入時指定的資料不改書檔、不寫資料庫，先存在電腦；Kobo 匯入後歸櫃時一起寫進資料庫並從暫存刪掉"""
    source = environment.fixture.sources / fx.SOURCE_PDF_NAME
    before = environment.snapshot()
    arguments = ("import", str(source), "--title", "指定的標題", "--author", "指定作者", "--publisher", "指定出版社",
                 "--add-shelf", "匯入時的書櫃")
    imported = dry_then_apply(environment, checks, arguments)
    checks.exit_code(imported, OK)
    checks.contains("stdout", imported.stdout, "書籍資料（Kobo 匯入後歸櫃時寫進資料庫）：標題：指定的標題", imported)
    checks.equal("書檔原樣複製（不改書檔）", file_digest(environment.fixture.volume / "Books" / fx.SOURCE_PDF_NAME),
                 file_digest(source))
    checks.require("匯入不寫資料庫", environment.snapshot().tables == before.tables, imported.describe())
    checks.equal("暫存一本", list(pending_books(environment)), [IMPORTED])
    pending_mode = (environment.fixture.home / PENDING_FILE).stat().st_mode & 0o777 if pending_books(environment) else None
    checks.equal("暫存檔權限 0600", pending_mode, 0o600)

    waiting = environment.kobo("shelve", "--apply")
    checks.exit_code(waiting, OK)
    checks.contains("還沒匯入時繼續等：stdout", waiting.stdout, "還沒被 Kobo 匯入，書籍資料先留著", waiting)
    checks.equal("還在等的不刪", list(pending_books(environment)), [IMPORTED])

    simulate_kobo_import(environment, IMPORTED)
    preview = environment.kobo("shelve")
    checks.contains("確認前看得到會蓋回：stdout", preview.stdout, "歸櫃時會改回匯入時指定的值", preview)
    shelved = dry_then_apply(environment, checks, ("shelve",))
    checks.exit_code(shelved, OK)
    for needle in ("指定的標題", "指定作者", "指定出版社", "匯入時的書櫃"):
        checks.contains("stdout", shelved.stdout, needle, shelved)
    require_values(environment, checks, IMPORTED, (("Title", "指定的標題"), ("Attribution", "指定作者"), ("Publisher", "指定出版社")))
    membership = environment.query(
        "select count(*) from ShelfContent where ShelfName = ? and ContentId = ? and _IsDeleted = 'false'",
        ("匯入時的書櫃", IMPORTED),
    )
    checks.equal("加入匯入時指定的書櫃", membership[0][0] if membership else 0, 1)
    checks.equal("寫進資料庫後從暫存刪掉", pending_books(environment), {})


def import_txt_cover(environment: Environment, checks: Checks) -> None:
    """txt 轉 epub 時指定封面：放進新產生的 epub（不算改既有書檔）"""
    require_converters()
    sources = environment.fixture.sources
    completed = environment.kobo(
        "import", str(sources / fx.BIG5_NAME), "--cover", str(sources / fx.SOURCE_COVER_NAME), "--apply"
    )
    checks.exit_code(completed, OK)
    checks.contains("stdout", completed.stdout, f"封面：{fx.SOURCE_COVER_NAME}", completed)
    found = sorted((environment.fixture.volume / "Books").glob("繁體故事*.epub"))
    if checks.require("產生 epub", len(found) == 1, completed.describe()):
        with zipfile.ZipFile(found[0]) as archive:
            images = [name for name in archive.namelist() if name.lower().endswith((".png", ".jpg", ".jpeg"))]
        checks.require("epub 裡有封面圖", len(images) >= 1, f"  項目：{images}")


def import_info_refused(environment: Environment, checks: Checks) -> None:
    sources = environment.fixture.sources
    pdf, epub = str(sources / fx.SOURCE_PDF_NAME), str(sources / fx.SOURCE_EPUB_NAME)
    before = environment.snapshot()
    for arguments, needle in (
        (("import", pdf, "--cover", str(sources / fx.SOURCE_COVER_NAME)), "--cover 只能用在 txt"),
        (("import", pdf, epub, "--title", "同一個標題"), "--title 只能在匯入一本時用"),
        (("import", pdf, "--language", "不是語言!!"), "語言"),
        (("import", pdf, "--series-number", "2"), "有集數就要指定系列"),
    ):
        completed = environment.kobo(*arguments, "--apply")
        checks.exit_code(completed, USAGE)
        checks.contains("stderr", completed.stderr, needle, completed)
    checks.unchanged("書籍資料有問題時不匯入", before, environment.snapshot())


def pending_list_and_clear(environment: Environment, checks: Checks) -> None:
    """kobo pending 列出暫存的資料；--clear --stale 只清別台 Kobo 或太舊（Kobo 還沒匯入）的，已匯入等著歸櫃的不清"""
    # 目前接上的 Kobo 的序號（.kobo/version 第 1 欄），跟暫存資料記下的比
    version = "THIS-KOBO,4.9.56,4.38.23852,4.9.56,4.9.56,00000000-0000-0000-0000-000000000383\n"
    (environment.fixture.volume / ".kobo" / "version").write_text(version, encoding=fx.ENCODING)
    path = environment.fixture.home / PENDING_FILE
    path.parent.mkdir(parents=True, exist_ok=True)
    old = "2026-01-01T00:00:00Z"
    books = {
        IMPORTED: {"title": "等著寫的", "imported": old},
        MANUAL: {"author": "已匯入還沒歸櫃", "imported": old},
        "file:///mnt/onboard/Books/別台的.epub": {"author": "某人", "device": "OTHER-KOBO", "imported": old},
    }
    path.write_text(json.dumps({"version": 1, "books": books}, ensure_ascii=False), encoding=fx.ENCODING)
    listed = environment.kobo("pending")
    checks.exit_code(listed, OK)
    for needle in (
        "暫存的匯入資料（3 本",
        f"Books/{fx.SOURCE_PDF_NAME}（記下於 2026-01-01，超過 30 天還沒被 Kobo 匯入）：標題：等著寫的",
        "Books/測試手冊.pdf（記下於 2026-01-01，可以歸櫃）",
        "Books/別台的.epub（記下於 2026-01-01，別台 Kobo）",
    ):
        checks.contains("stdout", listed.stdout, needle, listed)

    shelved = environment.kobo("shelve")
    checks.contains("歸櫃時提示別台的：stdout", shelved.stdout, "別台 Kobo 匯入時記下的書籍資料，不寫進這台：Books/別台的.epub", shelved)

    dry = environment.kobo("pending", "--clear", "--stale")
    checks.exit_code(dry, OK)
    checks.contains("stdout", dry.stdout, "將清除 2 本的暫存資料", dry)
    checks.equal("dry-run 不清", len(pending_books(environment)), 3)
    cleared = environment.kobo("pending", "--clear", "--stale", "--apply")
    checks.exit_code(cleared, OK)
    checks.contains("stdout", cleared.stdout, "已清除 2 本的暫存資料", cleared)
    checks.equal("已匯入、等著歸櫃的不清", list(pending_books(environment)), [MANUAL])
    everything = environment.kobo("pending", "--clear", "--apply")
    checks.exit_code(everything, OK)
    checks.equal("全部清掉", pending_books(environment), {})


def import_refused_on_unreadable_pending(environment: Environment, checks: Checks) -> None:
    """暫存檔讀不懂時，指定了書籍資料的匯入在複製任何書之前就擋下"""
    path = environment.fixture.home / PENDING_FILE
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text("not json", encoding=fx.ENCODING)
    before = environment.snapshot()
    source = str(environment.fixture.sources / fx.SOURCE_PDF_NAME)
    completed = environment.kobo("import", source, "--title", "標題", "--apply")
    checks.exit_code(completed, FAILED)
    checks.contains("stderr", completed.stderr, "暫存的匯入資料讀不懂，還沒複製任何書", completed)
    checks.unchanged("沒有複製書", before, environment.snapshot())
    checks.equal("暫存檔不動", path.read_text(encoding=fx.ENCODING), "not json")


META_CASES: Final[Sequence[Case]] = (
    Case("import --apply：指定的書籍資料先存在電腦，Kobo 匯入後 shelve 一起寫進資料庫", import_info_written_at_shelve),
    Case("import --apply：txt 轉 epub 時指定封面", import_txt_cover),
    Case("import：--cover 用在非 txt、多本指定標題、格式不對都是用法錯誤", import_info_refused),
    Case("pending：列出暫存的匯入資料，--clear --stale 只清別台或太舊的", pending_list_and_clear),
    Case("import：暫存檔讀不懂時，複製任何書之前就擋下", import_refused_on_unreadable_pending),
    Case("edit-meta：預覽不寫入、列出舊值→新值", preview_writes_nothing),
    Case("edit-meta --apply：六個第一級欄位與正規化", every_field_apply),
    Case("edit-meta --apply：改作者連同章節列、清空作者讀音", author_with_chapters),
    Case("edit-meta --apply：改標題清空標題讀音", title_clears_kana),
    Case("edit-meta：ISBN、語言、集數格式不對是用法錯誤", format_refused),
    Case("edit-meta --apply：加入系列（四欄、沿用 SeriesID）", series_set),
    Case("edit-meta --apply：清除系列", series_clear),
    Case("mark-unread --apply：Kobo Utilities 的欄位組", mark_unread),
    Case("mark-read --apply：兩本一起標為已讀", mark_read),
    Case("mark-read：已經是已讀時不寫入", already_read_writes_nothing),
    Case("edit-meta／mark-read：書城書整批拒絕", store_book_refused),
    Case("edit-meta：--expect 過期拒絕、符合時寫入", stale_refused),
    Case("edit-meta --apply：多選清空作者與出版社", batch_clear),
    golden_case("book-info", ("book-info", "星河旅人")),
)
