"""黑箱案例：只透過 kobo 的子命令操作，再用 sqlite3 與檔案系統檢查結果。

每個案例拿到的都是剛重建的 fixture（fixture.build），互不影響。
"""

import dataclasses
import json
import re
import shutil
import sqlite3
import tempfile
import zipfile
from collections.abc import Sequence
from pathlib import Path
from typing import Final

import fixture as fx
from harness import (
    Case,
    Change,
    Checks,
    Completed,
    Environment,
    KnownGap,
    SkipCase,
    Tables,
    added,
    changed,
    read_tables,
    removed,
    sidecar,
    volume_only,
)

DRY_RUN_NOTICE: Final = "（dry-run）"
OK: Final = 0
FAILED: Final = 1
USAGE: Final = 2
# 寫入前的檢查沒過（殘留的 -wal、被鎖住、過期、空間不足），Kobo 沒有變更
REFUSED: Final = 3
NEW_TITLE: Final = "正式手冊"
SHELF_SQL: Final = "select Name, _IsDeleted, Type, _IsSynced from Shelf where Name = ?"
# 跟 Kobo 一樣標記刪除：改這三欄、不刪列
MARKED_DELETED_COLUMNS: Final = ("DateModified", "_IsDeleted", "_IsSynced")
MEMBERSHIP_SQL: Final = "select _IsDeleted, _IsSynced from ShelfContent where ShelfName = ? and ContentId = ?"
PLAN_VERB: Final = re.compile(r"^(\s+)[將已]", re.MULTILINE)
ALL_MEMBERSHIPS_SQL: Final = "select ShelfName, ContentId, _IsDeleted from ShelfContent order by 1, 2"


def import_arguments(environment: Environment) -> tuple[str, ...]:
    sources = environment.fixture.sources
    return (
        "import",
        str(sources / fx.SOURCE_EPUB_NAME),
        str(sources / fx.SOURCE_PDF_NAME),
        str(sources / fx.GB18030_NAME),
        str(sources / fx.BIG5_NAME),
        "--shelf",
        "新櫃",
        "--author",
        "測試作者",
    )


# 會寫入的子命令（不含 --apply）；import 的參數依環境決定，另外處理
WRITE_COMMANDS: Final[Sequence[tuple[str, tuple[str, ...]]]] = (
    ("shelve", ("shelve",)),
    ("clean", ("clean",)),
    ("rename", ("rename", fx.RENAMEABLE_PDF.rsplit("/", 1)[-1], NEW_TITLE)),
    ("move --to", ("move", "星河旅人", "--to", "旅行")),
    ("move --to --keep", ("move", "星河旅人", "--to", "旅行", "--keep")),
    ("move --remove-from", ("move", "雲端講義", "--remove-from", "旅行")),
)


def membership(environment: Environment, shelf: str, content_id: str) -> list[tuple[object, ...]]:
    return environment.query(MEMBERSHIP_SQL, (shelf, content_id))


def require_backup(environment: Environment, checks: Checks, original: Tables, completed: Completed) -> None:
    """寫入前要備份：XDG_DATA_HOME 的 kobo-management/backups/db/ 底下恰好一份，每個資料表的內容等於寫入前"""
    backups = environment.backups()
    if checks.equal("應產生一份備份", len(backups), 1):
        checks.require("備份的資料表應等於寫入前", read_tables(backups[0]) == original, completed.describe())
    checks.contains("輸出", completed.stdout, "已備份資料庫", completed)


def require_written(
    environment: Environment,
    checks: Checks,
    original: Tables,
    completed: Completed,
    expected: Sequence[Change],
    ignored: Sequence[tuple[str, str]] = (),
) -> None:
    """每個 --apply 共用：成功、恰好一份等於寫入前的備份、資料表變化恰好是 expected、不留 -wal／-shm"""
    checks.exit_code(completed, OK)
    require_backup(environment, checks, original, completed)
    checks.changes(original, environment.tables(), expected, ignored)
    require_no_sidecars(environment, checks)


def require_no_sidecars(environment: Environment, checks: Checks) -> None:
    database = environment.fixture.database
    leftovers = [suffix for suffix in ("-wal", "-shm") if sidecar(database, suffix).exists()]
    checks.equal("寫入後不應留下 -wal／-shm", leftovers, [])


def plan_lines(text: str) -> list[str]:
    """動作清單（兩個空白開頭的行）去掉開頭的「將」／「已」，用來比對 dry-run 與 --apply 印的是否一致"""
    return [PLAN_VERB.sub(r"\1", line) for line in text.splitlines() if line.startswith("  ")]


def dry_then_apply(environment: Environment, checks: Checks, arguments: tuple[str, ...]) -> Completed:
    dry_run = environment.kobo(*arguments)
    applied = environment.kobo(*arguments, "--apply")
    checks.equal("dry-run 與 --apply 的動作清單應一致", plan_lines(applied.stdout), plan_lines(dry_run.stdout))
    return applied


# ── 1. dry-run 不寫入 ─────────────────────────────────────────


def dry_run_case(arguments: tuple[str, ...] | None) -> Case:
    def run(environment: Environment, checks: Checks) -> None:
        if arguments is None:
            require_converters()
        command = import_arguments(environment) if arguments is None else arguments
        before = environment.snapshot()
        completed = environment.kobo(*command)
        checks.exit_code(completed, OK)
        checks.contains("stdout", completed.stdout, DRY_RUN_NOTICE, completed)
        checks.unchanged(f"kobo {command[0]}（dry-run）", before, environment.snapshot())

    name = (
        "import" if arguments is None else " ".join(arguments[:1] + tuple(a for a in arguments if a.startswith("--")))
    )
    return Case(f"dry-run 不寫入：{name}", run)


# ── 2. --apply 的資料庫變化 ───────────────────────────────────


def shelve_apply(environment: Environment, checks: Checks) -> None:
    original = environment.tables()
    before = environment.query(ALL_MEMBERSHIPS_SQL)
    completed = dry_then_apply(environment, checks, ("shelve",))
    newly_shelved = (("小說", fx.UNSHELVED_IN_FOLDER), ("散文", fx.FINISHED_PDF), ("散文", fx.DUPLICATE_B))
    require_written(
        environment,
        checks,
        original,
        completed,
        [
            # 復原跟新增一樣標 _IsSynced='false'，下次同步才會把復原上傳
            *changed("Shelf", ("散文",), "_IsDeleted", "LastModified", "_IsSynced"),
            *(added("ShelfContent", shelf, fx.sideloaded(relative)) for shelf, relative in newly_shelved),
        ],
    )
    checks.equal(
        "散文（原本標記刪除）應被復原且待同步",
        environment.query(SHELF_SQL, ("散文",)),
        [("散文", "false", "UserTag", "false")],
    )
    for shelf, relative in (
        ("小說", fx.UNSHELVED_IN_FOLDER),
        ("散文", fx.FINISHED_PDF),
        ("散文", fx.DUPLICATE_B),
    ):
        checks.equal(
            f"{relative} 應加入 {shelf}", membership(environment, shelf, fx.sideloaded(relative)), [("false", "false")]
        )
    after = environment.query(ALL_MEMBERSHIPS_SQL)
    checks.equal("只新增不移除：原有的書櫃內容都還在且狀態不變", [row for row in before if row not in after], [])
    again = environment.kobo("shelve")
    checks.contains("第二次 shelve", again.stdout, "已是最新狀態", again)


def rename_apply(environment: Environment, checks: Checks) -> None:
    original = environment.tables()
    files_before = {key for key in environment.snapshot().files if key.startswith("volume/Books")}
    completed = dry_then_apply(environment, checks, ("rename", "測試手冊", NEW_TITLE))
    content_id = fx.sideloaded(fx.RENAMEABLE_PDF)
    require_written(environment, checks, original, completed, changed("content", (content_id,), "Title"))
    checks.equal(
        "content.Title 應改成新標題",
        environment.query("select Title from content where ContentID = ?", (content_id,)),
        [(NEW_TITLE,)],
    )
    checks.equal(
        "章節列（ContentType 9）不應被改",
        environment.query("select Title from content where ContentID = ?", (fx.RENAMEABLE_CHAPTER,)),
        [(fx.RENAMEABLE_TITLE,)],
    )
    checks.equal(
        "不改檔名、不搬檔案",
        {key for key in environment.snapshot().files if key.startswith("volume/Books")},
        files_before,
    )


def kepub_found_by_book_stem(environment: Environment, checks: Checks) -> None:
    """標題改掉後，.kepub.epub 的書仍能用不含 .kepub 的檔名指定"""
    content_id = fx.sideloaded(fx.READING_KEPUB)
    renamed = "改過的星河"
    completed = environment.kobo("rename", "星河旅人", renamed, "--apply")
    checks.exit_code(completed, OK)
    checks.equal(
        "content.Title 應改成新標題",
        environment.query("select Title from content where ContentID = ?", (content_id,)),
        [(renamed,)],
    )
    for query in ("星河旅人", "星河旅人.kepub", "星河旅人.kepub.epub"):
        found = environment.kobo("rename", query, "再改一次")
        checks.exit_code(found, OK)
        checks.contains(f"用「{query}」指定", found.stdout, fx.READING_KEPUB, found)


def move_to_apply(environment: Environment, checks: Checks) -> None:
    original = environment.tables()
    content_id = fx.sideloaded(fx.READING_KEPUB)
    completed = dry_then_apply(environment, checks, ("move", "星河旅人", "--to", "旅行"))
    require_written(
        environment,
        checks,
        original,
        completed,
        [
            added("ShelfContent", "旅行", content_id),
            *changed("ShelfContent", ("小說", content_id), *MARKED_DELETED_COLUMNS),
        ],
    )
    checks.equal("應加入旅行", membership(environment, "旅行", content_id), [("false", "false")])
    checks.equal("應從小說標記刪除（列還在）", membership(environment, "小說", content_id), [("true", "false")])
    checks.contains("輸出", completed.stdout, "之後執行 shelve 會再加回去", completed)


def move_keep_apply(environment: Environment, checks: Checks) -> None:
    original = environment.tables()
    content_id = fx.sideloaded(fx.READING_KEPUB)
    completed = dry_then_apply(environment, checks, ("move", "星河旅人", "--to", "旅行", "--keep"))
    require_written(environment, checks, original, completed, [added("ShelfContent", "旅行", content_id)])
    checks.equal("應加入旅行", membership(environment, "旅行", content_id), [("false", "false")])
    checks.equal("--keep 應保留原本的小說", membership(environment, "小說", content_id), [("false", "true")])


def move_new_shelf_apply(environment: Environment, checks: Checks) -> None:
    original = environment.tables()
    completed = dry_then_apply(environment, checks, ("move", "山居筆記", "霧港來信", "--to", "新書櫃"))
    require_written(
        environment,
        checks,
        original,
        completed,
        [
            added("Shelf", "新書櫃"),
            added("ShelfContent", "新書櫃", fx.sideloaded(fx.FINISHED_PDF)),
            added("ShelfContent", "新書櫃", fx.sideloaded(fx.UNSHELVED_IN_FOLDER)),
        ],
    )
    checks.equal("應建立新書櫃", environment.query(SHELF_SQL, ("新書櫃",)), [("新書櫃", "false", "UserTag", "false")])
    for relative in (fx.FINISHED_PDF, fx.UNSHELVED_IN_FOLDER):
        checks.equal(
            f"{relative} 應在新書櫃", membership(environment, "新書櫃", fx.sideloaded(relative)), [("false", "false")]
        )
    checks.equal(
        "已標記刪除的舊書櫃內容維持原狀",
        membership(environment, "舊書櫃", fx.sideloaded(fx.FINISHED_PDF)),
        [("true", "true")],
    )


def move_remove_apply(environment: Environment, checks: Checks) -> None:
    original = environment.tables()
    count_before = environment.query("select count(*) from ShelfContent")
    completed = dry_then_apply(environment, checks, ("move", "雲端講義", "--remove-from", "旅行"))
    drive_book = fx.sideloaded(fx.DRIVE_PDF)
    require_written(
        environment, checks, original, completed, changed("ShelfContent", ("旅行", drive_book), *MARKED_DELETED_COLUMNS)
    )
    checks.equal(
        "--remove-from 應標記刪除", membership(environment, "旅行", fx.sideloaded(fx.DRIVE_PDF)), [("true", "false")]
    )
    checks.equal("不實際刪列", environment.query("select count(*) from ShelfContent"), count_before)


def clean_apply(environment: Environment, checks: Checks) -> None:
    original = environment.tables()
    volume = environment.fixture.volume
    before = environment.snapshot()
    completed = environment.kobo("clean", "--apply")
    require_written(
        environment,
        checks,
        original,
        completed,
        [
            removed("GDriveItem", "drive-1"),
            removed("content", fx.STORE_PENDING),
            removed("content", fx.STORE_PENDING_CHAPTER),
            removed("volume_tabs", fx.STORE_PENDING, fx.DEFAULT_TAB_ID),
            removed("ShelfContent", "旅行", fx.STORE_PENDING),
        ],
    )
    for relative in (*fx.JUNK_FILES, fx.PENDING_COVER, ".Spotlight-V100"):
        checks.require(f"應刪除 {relative}", not (volume / relative).exists())
    checks.require("垃圾桶只清內容、保留 .Trashes/501", (volume / ".Trashes/501").is_dir())
    for marker in (".metadata_never_index", ".fseventsd/no_log"):
        checks.require(f"應建立 {marker}", (volume / marker).exists())
    checks.equal(
        "只刪未下載的 Drive 清單", environment.query("select Path from GDriveItem"), [(fx.DRIVE_DOWNLOADED_PATH,)]
    )
    store_rows = "select ContentID from content where ContentID = ? or BookID = ?"
    checks.equal("未下載的書城書（含章節列）應刪除", environment.query(store_rows, (fx.STORE_PENDING,) * 2), [])
    checks.equal(
        "已下載的書城書保留",
        environment.query(store_rows, (fx.STORE_DOWNLOADED,) * 2),
        [(fx.STORE_DOWNLOADED,)],
    )
    checks.equal(
        "volume_tabs 只剩已下載的", environment.query("select volumeId from volume_tabs"), [(fx.STORE_DOWNLOADED,)]
    )
    checks.equal("ShelfContent 不再參照未下載的書", membership(environment, "旅行", fx.STORE_PENDING), [])
    kept = [
        key
        for key in before.files
        if any(
            key.startswith(f"volume/{prefix}")
            for prefix in ("Books/", ".kobo/dict", ".kobo/iink", "fonts/", "My Notebooks")
        )
        and not any(key.endswith(junk) for junk in fx.JUNK_FILES)
    ]
    after = environment.snapshot()
    checks.equal("書檔與韌體目錄不動", [key for key in kept if after.files.get(key) != before.files[key]], [])


def import_apply(environment: Environment, checks: Checks) -> None:
    before_database = environment.snapshot()
    sources = environment.fixture.sources
    completed = environment.kobo(
        "import", str(sources / fx.SOURCE_EPUB_NAME), str(sources / fx.SOURCE_PDF_NAME), "--shelf", "新櫃", "--apply"
    )
    checks.exit_code(completed, OK)
    shelf = environment.fixture.volume / "Books" / "新櫃"
    pdf = shelf / fx.SOURCE_PDF_NAME
    checks.require(
        "pdf 應原樣複製到 Books/新櫃/", pdf.exists() and pdf.read_bytes() == fx.placeholder(fx.SOURCE_PDF_NAME)
    )
    epubs = sorted(path.name for path in shelf.glob("要匯入的書*.epub")) if shelf.is_dir() else []
    checks.require("epub 應放進 Books/新櫃/（有 kepubify 時是 .kepub.epub）", len(epubs) == 1, f"  實際：{epubs}")
    after = environment.snapshot()
    checks.require("匯入不寫資料庫", after.tables == before_database.tables)
    database_files = [key for key in after.files if key.startswith("volume/.kobo/KoboReader")]
    checks.equal(
        "資料庫檔案逐位元組不變",
        [after.files[key] for key in database_files],
        [before_database.files.get(key) for key in database_files],
    )
    checks.equal("匯入不產生資料庫備份", environment.backups(), [])


def epub_text(path: Path) -> str:
    with zipfile.ZipFile(path) as archive:
        return "".join(
            archive.read(name).decode(fx.ENCODING, errors="replace")
            for name in archive.namelist()
            if name.endswith((".xhtml", ".html", ".htm"))
        )


def require_converters() -> None:
    """txt 的 dry-run 也要 opencc 與 kaf-cli（書名轉繁體）；不經 mise 執行時 PATH 上沒有"""
    if shutil.which("opencc") is None or shutil.which("kaf-cli") is None:
        raise SkipCase("PATH 上沒有 opencc／kaf-cli（經 mise run blackbox 執行才會有）")


def import_txt_apply(environment: Environment, checks: Checks) -> None:
    require_converters()
    sources = environment.fixture.sources
    completed = environment.kobo(
        "import", str(sources / fx.GB18030_NAME), str(sources / fx.BIG5_NAME), "--author", "測試作者", "--apply"
    )
    checks.exit_code(completed, OK)
    checks.contains("輸出", completed.stdout, "gb18030", completed)
    checks.contains("輸出", completed.stdout, "big5", completed)
    books = environment.fixture.volume / "Books"
    for stem, expected in (
        ("簡體小說", ("軟體", "滑鼠", "我們今天去學校")),
        ("繁體故事", ("我們今天去學校", "這個問題")),
    ):
        found = sorted(books.glob(f"{stem}*.epub"))
        if not checks.require(f"應產生 Books/{stem}.epub（書名轉繁體）", len(found) == 1, completed.describe()):
            continue
        text = epub_text(found[0])
        for phrase in expected:
            checks.require(f"{found[0].name} 內文應含「{phrase}」（解碼並轉繁體）", phrase in text)


# ── 3. 唯讀子命令的 golden ─────────────────────────────────────


def golden_case(name: str, arguments: tuple[str, ...], gap: str = "") -> Case:
    """golden/<name>.txt 是正確的輸出；gap 不是空的時 app 還沒做對，只有那一份比對應該失敗"""

    def run(environment: Environment, checks: Checks) -> None:
        before = environment.snapshot()
        completed = environment.kobo(*arguments)
        checks.exit_code(completed, OK)
        checks.equal("stderr 應為空", completed.stderr, "")
        environment.golden(checks, name, completed, known_gap=bool(gap))
        checks.unchanged(f"kobo {' '.join(arguments)}", before, environment.snapshot())

    known_gap = KnownGap(gap, (f"輸出應等於 golden/{name}.txt",)) if gap else None
    return Case(f"golden：{' '.join(arguments)}", run, known_gap)


def books_csv(environment: Environment, checks: Checks) -> None:
    """books --csv 印到 stdout：表格的預設欄位與預設順序，CRLF 換行、不加 BOM（存成檔案的才加）；
    golden 照 .gitattributes 存成 LF，比對前把 CRLF 換成 LF"""
    before = environment.snapshot()
    completed = environment.kobo("books", "--csv")
    checks.exit_code(completed, OK)
    checks.equal("stderr 應為空", completed.stderr, "")
    checks.require("stdout 不加 BOM", not completed.stdout.startswith("\ufeff"), completed.describe())
    lines = completed.stdout.split("\n")[:-1]
    checks.require("每一行都是 CRLF 結尾", all(line.endswith("\r") for line in lines), completed.describe())
    normalized = dataclasses.replace(completed, stdout=completed.stdout.replace("\r\n", "\n"))
    environment.golden(checks, "books-csv", normalized, known_gap=False)
    checks.unchanged("kobo books --csv", before, environment.snapshot())


def reading_log_export(environment: Environment, checks: Checks) -> None:
    """--output 寫到電腦上的檔案：內容等於印到 stdout 的 Markdown，Kobo 與 HOME 逐位元組不變"""
    expected = environment.kobo("reading-log")
    checks.exit_code(expected, OK)
    output = environment.fixture.home.parent / "閱讀紀錄.md"
    before = environment.snapshot()
    completed = environment.kobo("reading-log", "--output", str(output))
    checks.exit_code(completed, OK)
    checks.contains("stdout", completed.stdout, "已匯出閱讀紀錄（4 本書）", completed)
    checks.equal("匯出的檔案應等於 stdout 的 Markdown", output.read_text(encoding="utf-8"), expected.stdout)
    checks.unchanged("kobo reading-log --output", before, environment.snapshot())


def reading_log_refuses_device(environment: Environment, checks: Checks) -> None:
    """--output 指到 Kobo 上（含繞路的 ..）要拒絕（用法錯誤），不在 Kobo 上建任何檔案"""
    volume = environment.fixture.volume
    for output in (volume / "閱讀紀錄.md", volume / ".kobo" / ".." / "Books" / "閱讀紀錄.md"):
        expect_failure(environment, checks, ("reading-log", "--output", str(output)), ("不能存到 Kobo 上",), USAGE)


# ── 4. 異常 ───────────────────────────────────────────────────


def expect_failure(
    environment: Environment,
    checks: Checks,
    arguments: tuple[str, ...],
    needles: Sequence[str],
    exit_code: int = FAILED,
    volume: Path | None = None,
) -> Completed:
    before = environment.snapshot()
    completed = environment.kobo(*arguments, volume=volume)
    checks.exit_code(completed, exit_code)
    for needle in needles:
        checks.contains("stderr", completed.stderr, needle, completed)
    checks.equal("失敗時 stdout 不應印出動作", [line for line in completed.stdout.splitlines() if line.strip()], [])
    checks.unchanged(f"kobo {arguments[0]} 失敗後", before, environment.snapshot())
    return completed


def missing_volume(environment: Environment, checks: Checks) -> None:
    missing = environment.fixture.volume.parent / "沒有接上的Kobo"
    sources = environment.fixture.sources
    for arguments in (
        ("report",),
        ("books",),
        ("shelves",),
        ("reading-log",),
        ("shelve", "--apply"),
        ("clean", "--apply"),
        ("rename", "測試手冊", NEW_TITLE, "--apply"),
        ("move", "星河旅人", "--to", "旅行", "--apply"),
        ("import", str(sources / fx.SOURCE_PDF_NAME), "--apply"),
    ):
        expect_failure(environment, checks, arguments, ("找不到", "KoboReader.sqlite"), volume=missing)
    checks.require("不應建立不存在的 Kobo 路徑", not missing.exists())


def ambiguous_book(environment: Environment, checks: Checks) -> None:
    for arguments in (
        ("rename", "同名之書.epub", NEW_TITLE, "--apply"),
        ("move", "同名之書", "--to", "旅行", "--apply"),
    ):
        expect_failure(environment, checks, arguments, ("對到 2 本", fx.DUPLICATE_A, fx.DUPLICATE_B))


def unknown_book(environment: Environment, checks: Checks) -> None:
    for arguments in (
        ("rename", "不存在的書", NEW_TITLE, "--apply"),
        ("move", "不存在的書", "--to", "旅行", "--apply"),
        ("move", "星河旅人", "不存在的書", "--to", "旅行", "--apply"),
    ):
        expect_failure(environment, checks, arguments, ("找不到「不存在的書」",))


def unknown_shelf(environment: Environment, checks: Checks) -> None:
    for shelf in ("沒有這個書櫃", "舊書櫃"):
        expect_failure(
            environment, checks, ("move", "星河旅人", "--remove-from", shelf, "--apply"), (f"沒有「{shelf}」",)
        )


def bad_encoding(environment: Environment, checks: Checks) -> None:
    require_converters()
    sources = environment.fixture.sources
    expect_failure(environment, checks, ("import", str(sources / fx.UNDECODABLE_NAME), "--apply"), ("無法判斷編碼",))
    expect_failure(
        environment,
        checks,
        ("import", str(sources / fx.GB18030_NAME), "--encoding", "big5", "--apply"),
        ("無法以 big5 解碼",),
    )


def usage_errors(environment: Environment, checks: Checks) -> None:
    sources = environment.fixture.sources
    expect_failure(
        environment, checks, ("move", "星河旅人", "--remove-from", "旅行", "--keep", "--apply"), ("--keep",), USAGE
    )
    expect_failure(environment, checks, ("import", str(sources / "沒有這個檔.epub"), "--apply"), ("不是檔案",), USAGE)
    expect_failure(
        environment,
        checks,
        ("import", str(sources / fx.SOURCE_PDF_NAME), "--shelf", "a/b"),
        ("--shelf 不能含「/」", "Books/<書櫃>/", "全形「／」", "move <書> --to <書櫃> --keep"),
        USAGE,
    )


def database_locked(environment: Environment, checks: Checks) -> None:
    """另一個連線持有寫鎖（整段執行期間都不放）時，寫入要拒絕（exit 3）、說清楚，不留下任何東西"""
    before = environment.snapshot()
    connection = sqlite3.connect(environment.fixture.database, isolation_level=None)
    try:
        connection.execute("begin exclusive")
        completed = environment.kobo("rename", "測試手冊", NEW_TITLE, "--apply")
    finally:
        connection.rollback()
        connection.close()
    checks.exit_code(completed, REFUSED)
    checks.contains("stderr", completed.stderr, "鎖住", completed)
    checks.equal("失敗時 stdout 不應說已改好", [line for line in completed.stdout.splitlines() if "已把" in line], [])
    checks.equal("寫入失敗時不應留下備份", [path.name for path in environment.backup_files()], [])
    checks.unchanged("假 Kobo", volume_only(before), volume_only(environment.snapshot()))


WAL_TITLE: Final = "只在 WAL 裡的標題"


def leave_wal_with_content(environment: Environment) -> None:
    """模擬 Kobo 寫入後還沒 checkpoint：主檔是舊的，WAL 裡有一筆改標題的交易"""
    database = environment.fixture.database
    with tempfile.TemporaryDirectory() as directory:
        staged = Path(directory) / database.name
        connection = sqlite3.connect(database)
        try:
            connection.execute("pragma wal_autocheckpoint = 0")
            connection.execute(
                "update content set Title = ? where ContentID = ?", (WAL_TITLE, fx.sideloaded(fx.UNSHELVED_IN_FOLDER))
            )
            connection.commit()
            for suffix in ("", "-wal"):
                shutil.copy(sidecar(database, suffix), sidecar(staged, suffix))
        finally:
            connection.close()
        for suffix in ("", "-wal"):
            shutil.copy(sidecar(staged, suffix), sidecar(database, suffix))


def wal_with_content(environment: Environment, checks: Checks) -> None:
    """有內容的 -wal 代表 Kobo 還有交易沒寫回主檔：讀要讀得到，寫入應拒絕（exit 3、不備份、不動任何檔案）"""
    leave_wal_with_content(environment)
    listed = environment.kobo("books")
    checks.contains("books 應讀到 WAL 裡的內容：stdout", listed.stdout, WAL_TITLE, listed)
    expect_failure(environment, checks, ("rename", "測試手冊", NEW_TITLE, "--apply"), ("-wal",), REFUSED)
    checks.equal("拒絕寫入時不應產生備份", [path.name for path in environment.backup_files()], [])
    wal_book = fx.sideloaded(fx.UNSHELVED_IN_FOLDER)
    for backup in environment.backups():
        titles = read_tables(backup)["content"].rows
        checks.require(
            "若照樣寫入，備份至少要含 WAL 裡的交易",
            any(row[0] == wal_book and WAL_TITLE in row for row in titles),
            f"  {backup.name} 裡 {fx.UNSHELVED_IN_FOLDER} 的標題不是「{WAL_TITLE}」",
        )


def wal_blocks_clean(environment: Environment, checks: Checks) -> None:
    """clean 要寫資料庫時，-wal 有交易就整個拒絕：連殘留檔、索引標記都不先動"""
    leave_wal_with_content(environment)
    expect_failure(environment, checks, ("clean", "--apply"), ("-wal",), REFUSED)
    checks.equal("拒絕寫入時不應產生備份", [path.name for path in environment.backup_files()], [])


def interrupted_write(environment: Environment, checks: Checks) -> None:
    """上次寫回被中斷、留下暫存檔：唯讀與寫入的指令都回 3，訊息直接給出結果與步驟，不叫使用者對裝置跑 sqlite3"""
    staging = sidecar(environment.fixture.database, ".kobo-writing")
    staging.write_bytes(b"half")
    for arguments in (
        ("report",),
        ("books",),
        ("shelves",),
        ("reading-log",),
        ("rename", "測試手冊", NEW_TITLE, "--apply"),
    ):
        completed = expect_failure(environment, checks, arguments, ("中斷", "完好", f"rm '{staging}'"), REFUSED)
        checks.require(f"kobo {arguments[0]}：不應叫使用者跑 sqlite3", "sqlite3" not in completed.stderr)


def empty_wal_apply(environment: Environment, checks: Checks) -> None:
    """只拒絕有內容的 -wal：FAT 上關閉後留下的空 -wal／-shm 不擋寫入，寫完要清掉"""
    database = environment.fixture.database
    for suffix in ("-wal", "-shm"):
        sidecar(database, suffix).write_bytes(b"")
    original = environment.tables()
    completed = environment.kobo("rename", "測試手冊", NEW_TITLE, "--apply")
    require_written(
        environment, checks, original, completed, changed("content", (fx.sideloaded(fx.RENAMEABLE_PDF),), "Title")
    )


LATE_TRASH_NAME: Final = "確認後才丟的書.pdf"
LISTED_TRASH: Final = ".Trashes/501/刪掉的書.pdf"
# clean --apply 在掃描之後、刪除之前會呼叫 mdutil：用假的 mdutil 模擬使用者在這段時間動了垃圾桶（參數是 -i off <volume>）
LATE_TRASH_MDUTIL: Final = f"""#!/bin/sh
printf book > "$3/.Trashes/501/{LATE_TRASH_NAME}"
printf meta > "$3/.Trashes/501/._{LATE_TRASH_NAME}"
echo "Indexing disabled."
"""
# 名單上的書換成同名的新檔（大小不同；FAT 的 mtime 只有 2 秒解析度，不靠時間差）
REPLACED_TRASH_CONTENT: Final = "換成另一本比較長的書"
REPLACED_TRASH_MDUTIL: Final = f"""#!/bin/sh
rm "$3/{LISTED_TRASH}"
printf '{REPLACED_TRASH_CONTENT}' > "$3/{LISTED_TRASH}"
echo "Indexing disabled."
"""


# 清除途中在 Finder 打開名單上的資料夾：寫入 .DS_Store 與 ._ 檔（不算變動，資料夾照樣刪）
FINDER_OPENED_MDUTIL: Final = """#!/bin/sh
printf finder > "$3/.Trashes/501/舊講義/.DS_Store"
printf meta > "$3/.Trashes/501/舊講義/._第一章.pdf"
echo "Indexing disabled."
"""


def finder_opened_trash_folder_removed(environment: Environment, checks: Checks) -> None:
    """名單上的資料夾只多了 Finder 的 .DS_Store、._ 檔：不算變動，照樣刪除"""
    folder = environment.fixture.volume / ".Trashes/501/舊講義"
    completed = environment.kobo("clean", "--apply", mdutil=FINDER_OPENED_MDUTIL)
    checks.exit_code(completed, OK)
    checks.require("只被 Finder 打開過的資料夾應刪除", not folder.exists(), completed.describe())
    checks.require("不應說有變動", "有變動" not in completed.stdout, completed.describe())


def hidden_only_trash(environment: Environment, checks: Checks) -> None:
    """垃圾桶裡只剩 ._*、.DS_Store：report 寫「只有系統隱藏檔」，clean 的垃圾桶不列明細、不算項數"""
    trash = environment.fixture.volume / ".Trashes/501"
    shutil.rmtree(trash)
    trash.mkdir()
    (trash / ".DS_Store").write_bytes(b"finder")
    (trash / "._刪掉的書.pdf").write_bytes(b"meta")
    report = environment.kobo("report")
    checks.exit_code(report, OK)
    checks.contains("report", report.stdout, "  Finder 垃圾桶: 只有系統隱藏檔，10B", report)
    clean = environment.kobo("clean")
    checks.exit_code(clean, OK)
    lines = clean.stdout.splitlines()
    trash_line = "  將刪除 [Finder 垃圾桶] .Trashes/501  10B"
    checks.require(f"clean 應有「{trash_line}」", trash_line in lines, clean.describe())
    if trash_line in lines:
        following = lines[lines.index(trash_line) + 1]
        checks.require("垃圾桶下面不應有明細", not following.startswith("      "), clean.describe())
    checks.contains("clean", clean.stdout, "共 4 項，", clean)


def hidden_only_junk_has_no_zero_total(environment: Environment, checks: Checks) -> None:
    """殘留只剩垃圾桶裡的系統隱藏檔：clean 不寫「共 0 項，…」"""
    volume = environment.fixture.volume
    for relative in fx.JUNK_FILES:
        (volume / relative).unlink(missing_ok=True)
    shutil.rmtree(volume / ".Spotlight-V100")
    shutil.rmtree(volume / ".Trashes/501")
    (volume / ".Trashes/501").mkdir()
    (volume / ".Trashes/501/.DS_Store").write_bytes(b"finder")
    clean = environment.kobo("clean")
    checks.exit_code(clean, OK)
    checks.contains("clean", clean.stdout, "  將刪除 [Finder 垃圾桶] .Trashes/501  6B", clean)
    checks.require("不應有「共 0 項」", "共 0 項" not in clean.stdout, clean.describe())


def late_trash_kept(environment: Environment, checks: Checks) -> None:
    """清除只刪掃描時列出的垃圾桶項目：掃描之後才丟進垃圾桶的書（與它的 ._ 檔）不刪，並在訊息裡說明"""
    trash = environment.fixture.volume / ".Trashes/501"
    completed = environment.kobo("clean", "--apply", mdutil=LATE_TRASH_MDUTIL)
    checks.exit_code(completed, OK)
    checks.require("名單上的垃圾應刪除", not (trash / "刪掉的書.pdf").exists(), completed.describe())
    for name in (LATE_TRASH_NAME, f"._{LATE_TRASH_NAME}"):
        checks.require(f"掃描後才丟的 {name} 不應刪除", (trash / name).exists(), completed.describe())
    checks.contains("stdout", completed.stdout, "垃圾桶裡有 1 項是確認之後才放進去的，沒有刪除。", completed)


DRIVE_PENDING_PATH: Final = "/待下載/遠方.epub"
# 清除途中（掃描之後、寫資料庫之前）Kobo 把書下載好了：書城書 IsDownloaded 變 true、Drive 的書出現在 content。
# macOS 的 sqlite3 關閉後會留下 -wal，先 checkpoint 清空，空的 -wal 不擋寫入
DOWNLOADED_MDUTIL: Final = f"""#!/bin/sh
/usr/bin/sqlite3 "$3/.kobo/KoboReader.sqlite" \\
  "update content set IsDownloaded = 'true' where ContentID = '{fx.STORE_PENDING}';
   insert into content (ContentID, ContentType, MimeType, Title, ___UserID)
     values ('file:///mnt/onboard/.kobo/google_drive{DRIVE_PENDING_PATH}', '6', 'application/epub+zip', '遠方', 'u');
   pragma wal_checkpoint(TRUNCATE);" > /dev/null
echo "Indexing disabled."
"""


def downloaded_during_clean_kept(environment: Environment, checks: Checks) -> None:
    """掃描之後才在 Kobo 上下載的書：書城書的紀錄、章節、書櫃關係、封面與 Drive 清單都不刪，並說明略過了幾筆"""
    volume = environment.fixture.volume
    completed = environment.kobo("clean", "--apply", mdutil=DOWNLOADED_MDUTIL)
    checks.exit_code(completed, OK)
    store_rows = "select count(*) from content where ContentID = ? or BookID = ?"
    checks.equal("書城書與章節都還在", environment.query(store_rows, (fx.STORE_PENDING,) * 2), [(2,)])
    checks.equal(
        "書櫃關係還在",
        environment.query("select count(*) from ShelfContent where ContentId = ?", (fx.STORE_PENDING,)),
        [(1,)],
    )
    checks.equal(
        "Drive 清單還在",
        environment.query("select count(*) from GDriveItem where Path = ?", (DRIVE_PENDING_PATH,)),
        [(1,)],
    )
    checks.require("封面還在", (volume / fx.PENDING_COVER).exists(), completed.describe())
    checks.contains(
        "stdout",
        completed.stdout,
        f"有 2 筆在確認之後已經下載到 Kobo，沒有刪除：{DRIVE_PENDING_PATH.lstrip('/')}、{fx.STORE_PENDING_TITLE}",
        completed,
    )
    require_no_sidecars(environment, checks)


def replaced_trash_kept(environment: Environment, checks: Checks) -> None:
    """名單上的項目在掃描之後被換成同名新檔：不刪，並在訊息裡列出名稱"""
    listed = environment.fixture.volume / LISTED_TRASH
    completed = environment.kobo("clean", "--apply", mdutil=REPLACED_TRASH_MDUTIL)
    checks.exit_code(completed, OK)
    checks.require("換成的同名新檔不應刪除", listed.exists(), completed.describe())
    if listed.exists():
        checks.equal("內容是新檔", listed.read_text(encoding="utf-8"), REPLACED_TRASH_CONTENT)
    checks.contains("stdout", completed.stdout, "垃圾桶裡這些項目在確認之後有變動，沒有刪除：刪掉的書.pdf", completed)


def fault_ignored_in_release(environment: Environment, checks: Checks) -> None:
    """故障注入只在 debug 或 fault-injection feature 的建置有效：release 版帶了 KOBO_FAULT 也照常寫入"""
    original = environment.tables()
    completed = environment.kobo(
        "rename", "測試手冊", NEW_TITLE, "--apply", extra_environment={"KOBO_FAULT": "fault:after-copy,before-rename"}
    )
    require_written(
        environment, checks, original, completed, changed("content", (fx.sideloaded(fx.RENAMEABLE_PDF),), "Title")
    )


def written_reminds_eject(environment: Environment, checks: Checks) -> None:
    """寫入成功後提醒退出 USB；clean 也一樣"""
    for arguments in (("rename", "測試手冊", NEW_TITLE, "--apply"), ("clean", "--apply")):
        completed = environment.kobo(*arguments)
        checks.exit_code(completed, OK)
        checks.contains("stdout", completed.stdout, "退出", completed)


# ── 5. 書城書不能改標題 ───────────────────────────────────────


def store_rename(environment: Environment, checks: Checks) -> None:
    for title in (fx.STORE_DOWNLOADED_TITLE, fx.STORE_PENDING_TITLE):
        expect_failure(environment, checks, ("rename", title, "改掉書城標題", "--apply"), ("書城",))


# ── shelf（新增、改名、刪除書櫃）：只動 UserTag、沒刪除的書櫃；改名撞到任何既有名稱（含已刪除）拒絕；
# 同名的 Books/<書櫃>/ 資料夾會在歸櫃時把舊名稱建回來；暫存的匯入資料裡的舊名稱跟著改

MEMBERS_SQL: Final = "select ContentId from ShelfContent where ShelfName = ? order by ContentId"
LIVE_MEMBERS_SQL: Final = "select ContentId from ShelfContent where ShelfName = ? and _IsDeleted = 'false' order by 1"
SHELF_PENDING_FILE: Final = "xdg-state/kobo-management/pending-imports.json"
FOLDER_WARNING: Final = "Books/小說/ 資料夾裡有"


def shelf_members(environment: Environment, sql: str, shelf: str) -> list[str]:
    return [str(row[0]) for row in environment.query(sql, (shelf,))]


def create_apply(environment: Environment, checks: Checks) -> None:
    """新增空的書櫃：一列 UserTag、未同步"""
    original = environment.tables()
    completed = dry_then_apply(environment, checks, ("shelf", "create", "  新櫃 "))
    require_written(environment, checks, original, completed, [added("Shelf", "新櫃")])
    checks.equal("新增的書櫃", environment.query(SHELF_SQL, ("新櫃",)), [("新櫃", "false", "UserTag", "false")])


def rename_then_shelve(environment: Environment, checks: Checks) -> None:
    """改名：書櫃與所有書櫃內容一起改（Id 不動）；暫存的匯入資料跟著改；歸櫃時同名資料夾把舊名稱建回來"""
    source = environment.fixture.sources / fx.SOURCE_PDF_NAME
    imported = environment.kobo("import", str(source), "--add-shelf", "小說", "--apply")
    checks.exit_code(imported, 0)
    original = environment.tables()
    old_members = shelf_members(environment, MEMBERS_SQL, "小說")
    shelf_id = environment.query("select Id from Shelf where Name = '小說'")
    completed = dry_then_apply(environment, checks, ("shelf", "rename", "小說", "長篇"))
    expected: list[Change] = [removed("Shelf", "小說"), added("Shelf", "長篇")]
    for content_id in old_members:
        expected += [removed("ShelfContent", "小說", content_id), added("ShelfContent", "長篇", content_id)]
    require_written(environment, checks, original, completed, expected)
    checks.equal("Id 不動", environment.query("select Id from Shelf where Name = '長篇'"), shelf_id)
    checks.equal("書櫃內容全部改名", shelf_members(environment, MEMBERS_SQL, "長篇"), old_members)
    for needle in (FOLDER_WARNING, "暫存的匯入資料裡有 1 本", "雲端的書櫃可能把名稱改回"):
        checks.contains("stdout", completed.stdout, needle, completed)
    pending = json.loads((environment.fixture.home / SHELF_PENDING_FILE).read_text(encoding=fx.ENCODING))["books"]
    checks.equal("暫存的匯入資料改成新名稱", [book["shelves"] for book in pending.values()], [["長篇"]])

    shelved = environment.kobo("shelve", "--apply")
    checks.exit_code(shelved, 0)
    checks.contains("歸櫃把舊名稱建回來", shelved.stdout, "建立書櫃：小說", shelved)
    checks.equal("小說又出現", environment.query(SHELF_SQL, ("小說",)), [("小說", "false", "UserTag", "false")])


def rename_refused(environment: Environment, checks: Checks) -> None:
    """新名稱撞到既有（含已刪除）的書櫃、原書櫃不在都拒絕，不寫入"""
    for arguments, needle in (
        (("shelf", "rename", "旅行", "散文", "--apply"), "含已刪除"),
        (("shelf", "rename", "旅行", "系列", "--apply"), "已有「系列」"),
        (("shelf", "rename", "舊書櫃", "x", "--apply"), "沒有「舊書櫃」"),
        (("shelf", "create", "小說", "--apply"), "已有「小說」"),
        (("shelf", "delete", "沒有的櫃", "--apply"), "沒有「沒有的櫃」"),
    ):
        expect_failure(environment, checks, arguments, (needle,))


def delete_apply(environment: Environment, checks: Checks) -> None:
    """刪除：書櫃與書櫃內容標記刪除（不刪列），書本身不動"""
    original = environment.tables()
    live = shelf_members(environment, LIVE_MEMBERS_SQL, "旅行")
    completed = dry_then_apply(environment, checks, ("shelf", "delete", "旅行"))
    expected = changed("Shelf", ("旅行",), "LastModified", "_IsDeleted", "_IsSynced")
    for content_id in live:
        expected += changed("ShelfContent", ("旅行", content_id), *MARKED_DELETED_COLUMNS)
    require_written(environment, checks, original, completed, expected)
    checks.equal("書櫃標記刪除", environment.query(SHELF_SQL, ("旅行",)), [("旅行", "true", "UserTag", "false")])
    checks.equal("書櫃內容都標記移出", shelf_members(environment, LIVE_MEMBERS_SQL, "旅行"), [])
    for needle in (f"{len(live)} 本書移出這個書櫃", "雲端的書櫃可能把名稱改回或把書櫃加回來"):
        checks.contains("stdout", completed.stdout, needle, completed)


CASES: Final[Sequence[Case]] = (
    *(dry_run_case(arguments) for _, arguments in WRITE_COMMANDS),
    dry_run_case(None),
    Case("--apply：shelve 只新增、復原標記刪除的書櫃", shelve_apply),
    Case("--apply：rename 只改 content.Title", rename_apply),
    Case("--apply：改過標題的 kepub 仍可用不含 .kepub 的檔名指定", kepub_found_by_book_stem),
    Case("--apply：move --to 移出原書櫃（標記刪除）", move_to_apply),
    Case("--apply：move --to --keep 保留原書櫃", move_keep_apply),
    Case("--apply：move --to 新書櫃", move_new_shelf_apply),
    Case("--apply：move --remove-from 標記刪除", move_remove_apply),
    Case("--apply：clean 殘留與未下載快取", clean_apply),
    Case("--apply：import epub／pdf 複製到書櫃資料夾", import_apply),
    Case("--apply：import GB18030／Big5 txt 轉繁體 epub", import_txt_apply),
    Case("--apply：空的 -wal／-shm（FAT 殘留）不擋寫入", empty_wal_apply),
    Case("--apply：掃描後才新增到垃圾桶的檔案不會被刪", late_trash_kept),
    Case("--apply：名單上的垃圾在掃描後被換成同名新檔就不刪", replaced_trash_kept),
    Case("--apply：名單上的資料夾只被 Finder 打開過（.DS_Store、._*）照樣刪", finder_opened_trash_folder_removed),
    Case("垃圾桶只有系統隱藏檔：不算項數、不列明細", hidden_only_trash),
    Case("殘留只剩垃圾桶的系統隱藏檔：不寫「共 0 項」", hidden_only_junk_has_no_zero_total),
    Case("--apply：掃描後才下載的書不刪紀錄", downloaded_during_clean_kept),
    golden_case("report", ("report",)),
    golden_case("books", ("books",)),
    golden_case("books-unshelved", ("books", "--unshelved")),
    Case("golden：books --csv（CRLF、不加 BOM、Kobo 不變）", books_csv),
    golden_case("shelves", ("shelves",)),
    golden_case("reading-log", ("reading-log",)),
    Case("reading-log --output 寫到電腦上，Kobo 不變", reading_log_export),
    Case("異常：reading-log --output 不能寫到 Kobo 上", reading_log_refuses_device),
    Case("異常：Kobo 路徑不存在", missing_volume),
    Case("異常：書名對到多本", ambiguous_book),
    Case("異常：書名對到零本", unknown_book),
    Case("異常：書櫃不存在或已刪除", unknown_shelf),
    Case("異常：txt 編碼錯誤", bad_encoding),
    Case("異常：參數錯誤", usage_errors),
    Case("異常：資料庫被另一個連線鎖住", database_locked),
    Case("異常：-wal 裡有未寫回的交易時拒絕寫入", wal_with_content),
    Case("異常：-wal 裡有未寫回的交易時 clean 什麼都不動", wal_blocks_clean),
    Case("異常：上次寫入中斷留下暫存檔時讀寫都停下", interrupted_write),
    Case("release 版忽略 KOBO_FAULT", fault_ignored_in_release),
    Case("寫入成功後提醒退出 USB", written_reminds_eject),
    Case("書城書不能改標題", store_rename),
    Case("shelf create --apply：新增空的書櫃", create_apply),
    Case("shelf rename --apply：書櫃內容一起改名、暫存的匯入資料跟著改，歸櫃時同名資料夾建回舊名稱", rename_then_shelve),
    Case("shelf：改名撞名（含已刪除）、書櫃不在都拒絕", rename_refused),
    Case("shelf delete --apply：標記刪除書櫃與書櫃內容", delete_apply),
)
