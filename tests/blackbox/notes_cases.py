"""notes、words、markups 的黑箱案例：列出與篩選（golden）、三種匯出格式、--output 不能寫到 Kobo、既有檔不覆寫、
韌體上沒有 Bookmark／WordList 表時是空清單加說明。全部只讀，Kobo 與 HOME 逐位元組不變。

markups：手寫註解（Bookmark 的 markup 列＋.kobo/markups 的 jpg／svg，依研究合成，fixture.add_markups）的清單、
匯出 PNG 與合成 PDF（找不到檔案的頁略過）、不能寫到 Kobo、既有檔不覆寫、沒有手寫時的說明。

delete-notes／delete-words（寫入）：dry-run 不變；--apply 只少選中的列、一份備份、刪除前另存到 ~/kobo-removed/<日期>/notes/；
書城書與手寫被拒、多選時略過且 .kobo/markups/ 不變；隱藏的列找不到；帶確認碼時內容被改過就整批不寫。"""

import json
import sqlite3
import struct
from collections.abc import Sequence
from pathlib import Path
from typing import Final

import fixture as fx
from cases import (
    DRY_RUN_NOTICE,
    FAILED,
    OK,
    REFUSED,
    USAGE,
    dry_then_apply,
    plan_lines,
    expect_failure,
    golden_case,
    require_written,
)
from harness import Case, Checks, Completed, Environment, file_digest, removed

NOTES_EXPORT: Final = "筆記.csv"


def export_matches_stdout(environment: Environment, checks: Checks) -> None:
    """每種格式 --output 寫出的檔案等於印到 stdout 的內容（CSV 檔多開頭的 BOM）；CSV 是 CRLF、Anki 有檔頭"""
    folder = environment.fixture.home.parent
    for command, extra, summary in (
        ("notes", (), "已匯出 5 則書籤與標註"),
        ("notes", ("--book", "星河旅人", "--kind", "highlight", "--kind", "note"), "已匯出 2 則書籤與標註"),
        ("words", ("--dictionary", "en"), "已匯出 3 個生字"),
    ):
        for index, format_name in enumerate(("markdown", "csv", "anki")):
            arguments = (command, *extra, "--format", format_name)
            expected = environment.kobo(*arguments)
            checks.exit_code(expected, OK)
            output = folder / f"{command}-{len(extra)}-{index}.txt"
            before = environment.snapshot()
            completed = environment.kobo(*arguments, "--output", str(output))
            checks.exit_code(completed, OK)
            checks.contains("stdout", completed.stdout, summary, completed)
            written = output.read_bytes().decode("utf-8")
            # CSV 檔開頭多一個 BOM（給 Excel），stdout 不加
            bom = "\ufeff" if format_name == "csv" else ""
            checks.equal(f"{' '.join(arguments)}：匯出檔應等於 stdout", written, bom + expected.stdout)
            if format_name == "csv":
                checks.require(f"{' '.join(arguments)}：stdout 不應有 BOM", not expected.stdout.startswith("\ufeff"))
            checks.unchanged(f"kobo {' '.join(arguments)} --output", before, environment.snapshot())
            if format_name == "csv":
                checks.require(f"{' '.join(arguments)}：CSV 應以 CRLF 換行", written.endswith("\r\n"))
            if format_name == "anki":
                checks.require(f"{' '.join(arguments)}：Anki 檔頭", written.startswith("#separator:tab\n#html:true\n"))


def anki_reports_skipped(environment: Environment, checks: Checks) -> None:
    """Anki 檔略過沒有原文的折角，摘要寫出略過幾則"""
    output = environment.fixture.home.parent / "anki.txt"
    completed = environment.kobo("notes", "--format", "anki", "--output", str(output))
    checks.exit_code(completed, OK)
    checks.contains("stdout", completed.stdout, "5 則書籤與標註；1 則沒有原文，略過（Anki）", completed)


def refuses_device_and_existing(environment: Environment, checks: Checks) -> None:
    """--output 在 Kobo 上拒絕（用法錯誤）；檔案已存在時沒加 --overwrite 拒絕、內容不變，加了才覆寫"""
    volume = environment.fixture.volume
    for command in ("notes", "words"):
        for output in (volume / NOTES_EXPORT, volume / ".kobo" / ".." / "Books" / NOTES_EXPORT):
            expect_failure(environment, checks, (command, "--output", str(output)), ("不能存到 Kobo",), USAGE)
    existing = environment.fixture.home.parent / NOTES_EXPORT
    existing.write_text("舊的內容", encoding="utf-8")
    expect_failure(environment, checks, ("notes", "--output", str(existing)), ("已經存在", "--overwrite"), USAGE)
    checks.equal("拒絕時既有檔不變", existing.read_text(encoding="utf-8"), "舊的內容")
    completed = environment.kobo("notes", "--format", "csv", "--output", str(existing), "--overwrite")
    checks.exit_code(completed, OK)
    checks.require("--overwrite 後應是 CSV", existing.read_text(encoding="utf-8").startswith("\ufeff書名,作者,類型"))


def unknown_book(environment: Environment, checks: Checks) -> None:
    expect_failure(environment, checks, ("notes", "--book", "沒有這本書"), ("找不到「沒有這本書」",))


def missing_tables(environment: Environment, checks: Checks) -> None:
    """舊韌體沒有 Bookmark／WordList 表：不失敗，Markdown 寫出說明；CSV 只有標題列，存檔的摘要寫出原因"""
    with sqlite3.connect(environment.fixture.database) as connection:
        connection.executescript("drop table Bookmark; drop table WordList;")
    connection.close()
    for command, needle in (("notes", "沒有 Bookmark 表"), ("words", "沒有 WordList 表")):
        completed = environment.kobo(command)
        checks.exit_code(completed, OK)
        checks.contains("stdout", completed.stdout, needle, completed)
        csv = environment.kobo(command, "--format", "csv")
        checks.equal(f"{command} CSV 只有標題列", len(csv.stdout.splitlines()), 1)
        output = environment.fixture.home.parent / f"{command}.csv"
        saved = environment.kobo(command, "--format", "csv", "--output", str(output))
        checks.exit_code(saved, OK)
        checks.contains("匯出摘要應寫出原因", saved.stdout, needle, saved)

PNG_SIGNATURE: Final = b"\x89PNG\r\n\x1a\n"
PNG_NAME: Final = "雲端講義 手寫 01.png"
SKIPPED: Final = "；1 頁在 Kobo 上找不到檔案，略過"
# 正確的輸出（手寫，跟 golden/ 一樣；golden/ 的檔案數已到上限，放在這裡）
MARKUPS_LISTING: Final = """手寫註解 2 頁

雲端講義
  1. 章節 30% · 2026-01-02 08:00 · 頁面＋筆跡
  2. 章節 80% · 2026-01-03 08:00 · 找不到檔案

手寫註解的檔案位置與格式依研究與合成樣本。
"""


def png_size(data: bytes) -> tuple[int, int] | None:
    """PNG 的 IHDR 寬高；不是 PNG 時 None"""
    if not data.startswith(PNG_SIGNATURE):
        return None
    width, height = struct.unpack(">II", data[16:24])
    return width, height


def output_folder(environment: Environment, name: str) -> Path:
    folder = environment.fixture.home.parent / name
    folder.mkdir()
    return folder


def listed(environment: Environment, checks: Checks) -> None:
    """依書分組、依章節內位置排；有檔案與找不到檔案的都列出，最後是檔案位置與格式來源的說明"""
    fx.add_markups(environment.fixture)
    before = environment.snapshot()
    completed = environment.kobo("markups")
    checks.exit_code(completed, OK)
    checks.equal("stderr 應為空", completed.stderr, "")
    checks.equal("markups 的輸出", completed.stdout, MARKUPS_LISTING)
    checks.unchanged("kobo markups", before, environment.snapshot())
    filtered = environment.kobo("markups", "--book", "星河旅人")
    checks.contains("stdout", filtered.stdout, "手寫註解 0 頁", filtered)
    notes = environment.kobo("notes", "--kind", "markup")
    checks.contains("notes --kind markup 也列出", notes.stdout, "共 2 則：手寫 2", notes)


def export_pdf(environment: Environment, checks: Checks) -> None:
    """合成 PDF：只收有檔案的頁；已存在時沒加 --overwrite 拒絕、內容不變，加了才覆寫"""
    fx.add_markups(environment.fixture)
    output = environment.fixture.home.parent / "手寫.pdf"
    before = environment.snapshot()
    completed = environment.kobo("markups", "--pdf", str(output))
    checks.exit_code(completed, OK)
    checks.contains("stdout", completed.stdout, f"已匯出 1 頁手寫（PDF）{SKIPPED}", completed)
    data = output.read_bytes()
    checks.require("應是 PDF", data.startswith(b"%PDF-1.4\n") and data.endswith(b"%%EOF\n"))
    checks.equal("一頁", data.count(b"/Type /Page "), 1)
    # 60×80 像素以 300 DPI 換算是 14.4×19.2 點
    checks.require("頁面大小依 300 DPI", b"/MediaBox [0 0 14.40 19.20]" in data)
    checks.unchanged("kobo markups --pdf", before, environment.snapshot())
    expect_failure(environment, checks, ("markups", "--pdf", str(output)), ("已經存在", "--overwrite"), USAGE)
    checks.equal("拒絕時既有檔不變", output.read_bytes(), data)
    overwritten = environment.kobo("markups", "--pdf", str(output), "--overwrite")
    checks.exit_code(overwritten, OK)


def export_png(environment: Environment, checks: Checks) -> None:
    """每頁一個 PNG（筆跡疊在頁面上，大小同頁面截圖）；資料夾裡已有同名檔時一個都不寫"""
    fx.add_markups(environment.fixture)
    folder = output_folder(environment, "手寫")
    before = environment.snapshot()
    completed = environment.kobo("markups", "--png", str(folder))
    checks.exit_code(completed, OK)
    checks.contains("stdout", completed.stdout, f"已匯出 1 頁手寫（PNG）{SKIPPED}", completed)
    checks.equal("資料夾裡的檔案", sorted(path.name for path in folder.iterdir()), [PNG_NAME])
    checks.equal("PNG 的大小同頁面截圖", png_size((folder / PNG_NAME).read_bytes()), fx.MARKUP_SIZE)
    checks.unchanged("kobo markups --png", before, environment.snapshot())
    expect_failure(environment, checks, ("markups", "--png", str(folder)), ("已經存在",), USAGE)
    missing = environment.fixture.home.parent / "沒有這個資料夾"
    expect_failure(environment, checks, ("markups", "--png", str(missing)), ("資料夾不存在",), USAGE)


def refuses_device(environment: Environment, checks: Checks) -> None:
    """--pdf／--png 在 Kobo 上拒絕（用法錯誤）"""
    fx.add_markups(environment.fixture)
    volume = environment.fixture.volume
    expect_failure(environment, checks, ("markups", "--pdf", str(volume / "手寫.pdf")), ("不能存到 Kobo",), USAGE)
    expect_failure(environment, checks, ("markups", "--png", str(volume / "Books")), ("不能存到 Kobo",), USAGE)
    expect_failure(environment, checks, ("markups", "--overwrite"), ("--overwrite",), USAGE)


def without_markups(environment: Environment, checks: Checks) -> None:
    """沒有手寫：清單是 0 頁加說明，匯出拒絕"""
    completed = environment.kobo("markups")
    checks.exit_code(completed, OK)
    checks.contains("stdout", completed.stdout, "沒有符合的手寫註解", completed)
    output = environment.fixture.home.parent / "手寫.pdf"
    expect_failure(environment, checks, ("markups", "--pdf", str(output)), ("沒有可以匯出的手寫頁",), USAGE)
    checks.require("拒絕時不寫出檔案", not output.exists())


MARKUPS_CASES: Final[Sequence[Case]] = (
    Case("markups 列出手寫頁，Kobo 不變", listed),
    Case("markups --pdf 合成 PDF、略過找不到檔案的頁、不覆寫既有檔", export_pdf),
    Case("markups --png 每頁一個 PNG、不覆寫既有檔", export_png),
    Case("異常：markups --pdf／--png 不能寫到 Kobo", refuses_device),
    Case("沒有手寫時 markups 是空清單加說明、匯出拒絕", without_markups),
)

# ── delete-notes／delete-words ───────────────────────────────

REMOVED_NOTES_GLOB: Final = "kobo-removed/*/notes/*.json"
CODE_PREFIX: Final = "確認碼："
NOVEL_TEXT_NOTES: Final = ("delete-notes", "--book", "星河旅人", "--kind", "highlight", "--kind", "note")


def apply_with_code(environment: Environment, checks: Checks, arguments: tuple[str, ...]) -> Completed:
    """先 dry-run 取確認碼，再 --apply --expect；動作清單應一致"""
    dry_run = environment.kobo(*arguments)
    checks.exit_code(dry_run, OK)
    codes = [line.removeprefix(CODE_PREFIX)[:10] for line in dry_run.stdout.splitlines() if line.startswith(CODE_PREFIX)]
    checks.equal("dry-run 應印出一個確認碼", len(codes), 1)
    applied = environment.kobo(*arguments, "--apply", "--expect", codes[0] if codes else "")
    checks.equal("dry-run 與 --apply 的動作清單應一致", plan_lines(applied.stdout), plan_lines(dry_run.stdout))
    return applied


def saved_copies(environment: Environment) -> list[Path]:
    return sorted(environment.fixture.home.glob(REMOVED_NOTES_GLOB))


def markup_digests(environment: Environment) -> dict[str, str]:
    folder = environment.fixture.volume / ".kobo/markups"
    return {path.name: file_digest(path) for path in sorted(folder.iterdir())}


def delete_dry_run(environment: Environment, checks: Checks) -> None:
    """dry-run（等同確認框按取消）：列出要刪的與確認碼，Kobo 與 HOME 都不變"""
    for arguments in (NOVEL_TEXT_NOTES, ("delete-words", "航標")):
        before = environment.snapshot()
        completed = environment.kobo(*arguments)
        checks.exit_code(completed, OK)
        for needle in (DRY_RUN_NOTICE, CODE_PREFIX, "~/kobo-removed/"):
            checks.contains("stdout", completed.stdout, needle, completed)
        checks.unchanged(f"kobo {arguments[0]}（dry-run）", before, environment.snapshot())


def delete_notes_apply(environment: Environment, checks: Checks) -> None:
    """只刪選中的兩列（真的刪列），一份備份；刪除前把整列另存成 JSON"""
    original = environment.tables()
    completed = apply_with_code(environment, checks, NOVEL_TEXT_NOTES)
    expected = [removed("Bookmark", "bookmark-1"), removed("Bookmark", "bookmark-3")]
    require_written(environment, checks, original, completed, expected)
    copies = saved_copies(environment)
    if checks.equal("應另存一份被刪的內容", len(copies), 1):
        saved = json.loads(copies[0].read_text(encoding=fx.ENCODING))
        checks.equal("另存的書籤", [row["BookmarkID"] for row in saved["Bookmark"]], ["bookmark-1", "bookmark-3"])
        checks.equal("另存的筆記原樣", saved["Bookmark"][1]["Annotation"], "*重點*：對照 [附錄] 的 #3 航線")
        checks.contains("stdout", completed.stdout, f"已另存被刪的內容 → {copies[0]}", completed)
    checks.equal("寫入成功後不留暫存檔", sorted(environment.fixture.home.glob("kobo-removed/*/notes/*.partial")), [])


def delete_skips_markups(environment: Environment, checks: Checks) -> None:
    """同一本有折角與手寫：只刪折角，手寫略過並說明；.kobo/markups/ 不變"""
    fx.add_markups(environment.fixture)
    markups = markup_digests(environment)
    original = environment.tables()
    completed = apply_with_code(environment, checks, ("delete-notes", "--book", "雲端講義"))
    require_written(environment, checks, original, completed, [removed("Bookmark", "bookmark-5")])
    for needle in ("略過 2 則", "手寫註解不刪"):
        checks.contains("stdout", completed.stdout, needle, completed)
    checks.equal(".kobo/markups/ 不變", markup_digests(environment), markups)


def delete_refusals(environment: Environment, checks: Checks) -> None:
    """書城書、手寫被拒（exit 3）；隱藏的列與不存在的生字找不到；沒指定範圍、--expect 沒帶 --apply 是用法錯誤。DB 都不變"""
    fx.add_markups(environment.fixture)
    for arguments, needles, exit_code in (
        (("delete-notes", "--id", "bookmark-6", "--apply"), ("書城書的標註會跟帳號同步",), REFUSED),
        (("delete-notes", "--id", fx.MARKUP_ID, "--apply"), ("手寫註解不刪",), REFUSED),
        (("delete-notes", "--kind", "markup"), ("手寫註解不刪",), REFUSED),
        (("delete-notes", "--id", "bookmark-4", "--apply"), ("已隱藏", "bookmark-4"), USAGE),
        (("delete-words", "沒有的字", "--apply"), ("生字本裡沒有這些字",), USAGE),
        (("delete-notes", "--apply"), ("--id",), USAGE),
        (("delete-notes", "--id", "bookmark-1", "--expect", "abc"), ("--apply",), USAGE),
    ):
        expect_failure(environment, checks, arguments, needles, exit_code)
    checks.equal("拒絕時不另存", saved_copies(environment), [])


def delete_range_needs_code(environment: Environment, checks: Checks) -> None:
    """用 --book／--kind／--search 指定範圍時 --apply 要帶確認碼：沒帶是用法錯誤、提示先 dry-run，DB 與 HOME 不變；只用 --id 不用"""
    for arguments in (
        ("delete-notes", "--book", "星河旅人", "--apply"),
        ("delete-notes", "--kind", "highlight", "--apply"),
        ("delete-notes", "--search", "港", "--apply"),
    ):
        expect_failure(environment, checks, arguments, ("--expect", "先不加 --apply"), USAGE)
    completed = environment.kobo("delete-notes", "--id", "bookmark-2", "--apply")
    checks.exit_code(completed, OK)


def delete_stale(environment: Environment, checks: Checks) -> None:
    """dry-run 之後筆記被改過：--apply --expect <確認碼> 在交易內發現不同，整批不寫、不備份、不另存"""
    arguments = ("delete-notes", "--book", "星河旅人", "--kind", "note", "--kind", "highlight")
    dry_run = environment.kobo(*arguments)
    checks.exit_code(dry_run, OK)
    codes = [line.removeprefix(CODE_PREFIX)[:10] for line in dry_run.stdout.splitlines() if line.startswith(CODE_PREFIX)]
    if not checks.equal("dry-run 應印出一個確認碼", len(codes), 1):
        return
    connection = sqlite3.connect(environment.fixture.database)
    try:
        connection.execute("update Bookmark set Annotation = '改過的筆記' where BookmarkID = 'bookmark-3'")
        connection.commit()
        connection.execute("pragma wal_checkpoint(TRUNCATE)")
    finally:
        connection.close()
    completed = expect_failure(environment, checks, (*arguments, "--apply", "--expect", codes[0]), ("確認碼",), FAILED)
    checks.contains("stderr", completed.stderr, "整批沒有刪除", completed)
    checks.equal("不符時不應留下備份", environment.backups(), [])
    checks.equal("不符時不另存", saved_copies(environment), [])
    checks.equal("不符時不留暫存檔", sorted(environment.fixture.home.glob("kobo-removed/*/notes/*.partial")), [])


def delete_words_apply(environment: Environment, checks: Checks) -> None:
    """從整個生字本刪除單字（真的刪列）"""
    original = environment.tables()
    completed = dry_then_apply(environment, checks, ("delete-words", "航標", "lighthouse"))
    expected = [removed("WordList", "航標"), removed("WordList", "lighthouse")]
    require_written(environment, checks, original, completed, expected)
    checks.contains("stdout", completed.stdout, "已從整個生字本刪除「航標」", completed)
    copies = saved_copies(environment)
    if checks.equal("應另存一份被刪的內容", len(copies), 1):
        saved = json.loads(copies[0].read_text(encoding=fx.ENCODING))
        checks.equal("另存的生字", sorted(row["Text"] for row in saved["WordList"]), ["lighthouse", "航標"])


DELETE_CASES: Final[Sequence[Case]] = (
    Case("dry-run 不寫入：delete-notes／delete-words", delete_dry_run),
    Case("--apply：delete-notes 只刪選中的列並先另存", delete_notes_apply),
    Case("--apply：delete-notes 略過手寫、.kobo/markups 不變", delete_skips_markups),
    Case("異常：delete-notes 書城書與手寫被拒、隱藏的列找不到", delete_refusals),
    Case("異常：delete-notes 範圍刪除的 --apply 沒帶確認碼時拒絕", delete_range_needs_code),
    Case("異常：delete-notes 確認碼之後內容被改過，整批不寫", delete_stale),
    Case("--apply：delete-words 從整個生字本刪除", delete_words_apply),
)


NOTES_CASES: Final[Sequence[Case]] = (
    golden_case("notes", ("notes",)),
    golden_case("notes-filtered", ("notes", "--book", "星河旅人", "--search", "星港")),
    golden_case("words", ("words",)),
    Case("notes／words --output 三種格式都等於 stdout，Kobo 不變", export_matches_stdout),
    Case("notes --format anki 略過沒有原文的折角", anki_reports_skipped),
    Case("異常：notes／words --output 不能寫到 Kobo、不覆寫既有檔", refuses_device_and_existing),
    Case("異常：notes --book 對到零本", unknown_book),
    Case("沒有 Bookmark／WordList 表時是空清單加說明", missing_tables),
    *MARKUPS_CASES,
    *DELETE_CASES,
)
