"""黑箱案例：cover set --book-file／cover restore --book-file（改寫 epub 書檔裡的封面）。

用合成的 epub 蓋掉假 Kobo 上的側載書：成功時 zip 結構合法、項目名稱與順序不變、只有封面項變、mimetype 第一且不壓縮，
最初的原書檔備份到 XDG_DATA_HOME 的 kobo-management/backups/books/<雜湊>/original.epub（0600），還原後與原檔逐位元組相同；資料庫不動。
有 encryption.xml（含字型混淆）或 rights.xml 的書拒絕並說明；書檔改好但快取寫入失敗時回報「書檔已改寫」。
"""

import io
import zipfile
from collections.abc import Sequence
from pathlib import Path
from typing import Final

import fixture as fx
from cases import FAILED, OK, dry_then_apply
from harness import Case, Checks, Environment, volume_only

BOOK: Final = fx.READING_KEPUB
BOOKS_BACKUP: Final = "books"
CONTAINER: Final = (
    '<?xml version="1.0"?><container xmlns="urn:oasis:names:tc:opendocument:xmlns:container" version="1.0">'
    '<rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/>'
    "</rootfiles></container>"
)
EPUB3_OPF: Final = (
    '<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0">'
    '<metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:identifier>urn:uuid:42</dc:identifier></metadata>'
    '<manifest><item id="c" href="images/cover.png" media-type="image/png" properties="cover-image"/>'
    '<item id="t" href="text.xhtml" media-type="application/xhtml+xml"/></manifest></package>'
)
EPUB2_OPF: Final = (
    '<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="2.0">'
    '<metadata><meta name="cover" content="img"/></metadata>'
    '<manifest><item id="img" href="cover.jpg" media-type="image/jpeg"/>'
    '<item id="t" href="text.xhtml" media-type="application/xhtml+xml"/></manifest></package>'
)
# kaf-cli 轉出的樣子：排版過的 OPF、沒有宣告封面
BARE_EPUB3_OPF: Final = (
    '<?xml version="1.0" encoding="UTF-8"?>\n<package xmlns="http://www.idpf.org/2007/opf" version="3.0">\n'
    '  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">\n    <dc:identifier>urn:uuid:7</dc:identifier>\n'
    '  </metadata>\n  <manifest>\n'
    '    <item id="t" href="text.xhtml" media-type="application/xhtml+xml"></item>\n  </manifest>\n</package>\n'
)
BARE_EPUB2_OPF: Final = (
    '<?xml version="1.0"?>\n<package xmlns="http://www.idpf.org/2007/opf" version="2.0">\n'
    "  <metadata>\n    <dc:title xmlns:dc=\"http://purl.org/dc/elements/1.1/\">書</dc:title>\n  </metadata>\n"
    '  <manifest>\n    <item id="t" href="text.xhtml" media-type="application/xhtml+xml"/>\n  </manifest>\n</package>\n'
)
TEXT: Final = "<html><body>星河旅人的內文。" + "內文" * 200 + "</body></html>"
OLD_COVER: Final = b"old-cover-bytes"
EPUB3_COVER: Final = "OEBPS/images/cover.png"
EPUB2_COVER: Final = "OEBPS/cover.jpg"
PNG_START: Final = b"\x89PNG"
JPEG_START: Final = b"\xff\xd8"


def make_epub(opf: str, cover: str | None, extra: Sequence[tuple[str, bytes]] = ()) -> bytes:
    buffer = io.BytesIO()
    with zipfile.ZipFile(buffer, "w") as archive:
        archive.writestr(zipfile.ZipInfo("mimetype"), "application/epub+zip", compress_type=zipfile.ZIP_STORED)
        archive.writestr("META-INF/container.xml", CONTAINER, compress_type=zipfile.ZIP_DEFLATED)
        for name, data in extra:
            archive.writestr(name, data, compress_type=zipfile.ZIP_DEFLATED)
        archive.writestr("OEBPS/content.opf", opf, compress_type=zipfile.ZIP_DEFLATED)
        if cover is not None:
            archive.writestr(cover, OLD_COVER, compress_type=zipfile.ZIP_STORED)
        archive.writestr("OEBPS/text.xhtml", TEXT, compress_type=zipfile.ZIP_DEFLATED)
    return buffer.getvalue()


def entries(data: bytes) -> list[tuple[str, int, int, bytes]]:
    """(名稱, 壓縮方式, CRC, 內容)，依中央目錄順序；壞掉的 zip 讓 zipfile 自己丟例外"""
    with zipfile.ZipFile(io.BytesIO(data)) as archive:
        if archive.testzip() is not None:
            raise zipfile.BadZipFile("CRC 不符")
        return [(info.filename, info.compress_type, info.CRC, archive.read(info)) for info in archive.infolist()]


def first_local_name(data: bytes) -> bytes:
    """檔案最前面的本地標頭的名稱（mimetype 必須是第一個）"""
    name_length = int.from_bytes(data[26:28], "little")
    return data[30 : 30 + name_length]


def book_path(environment: Environment) -> Path:
    return environment.fixture.volume / BOOK


def book_backups(environment: Environment) -> list[Path]:
    root = environment.fixture.backups_root / BOOKS_BACKUP
    return sorted(root.glob("*/*.epub")) if root.is_dir() else []


def cover_image(environment: Environment) -> str:
    return str(environment.fixture.sources / fx.SOURCE_COVER_NAME)


def rewrite_then_restore(opf: str, cover: str, start: bytes, label: str) -> Case:
    def run(environment: Environment, checks: Checks) -> None:
        original = make_epub(opf, cover)
        book_path(environment).write_bytes(original)
        before = environment.snapshot()
        completed = dry_then_apply(environment, checks, ("cover", "set", BOOK, cover_image(environment), "--book-file"))
        checks.exit_code(completed, OK)
        for needle in ("已改寫書檔裡的封面", cover, "kobo-management/backups/books/", "資料庫不動"):
            checks.contains("stdout", completed.stdout, needle, completed)
        rewritten = book_path(environment).read_bytes()
        old, new = entries(original), entries(rewritten)
        checks.equal("項目名稱與順序不變", [entry[0] for entry in new], [entry[0] for entry in old])
        unchanged_new = [entry for entry in new if entry[0] != cover]
        checks.equal("沒換的項目不變", unchanged_new, [entry for entry in old if entry[0] != cover])
        new_cover = next((entry[3] for entry in new if entry[0] == cover), b"")
        checks.require("封面換成原本的格式", new_cover.startswith(start), repr(new_cover[:8]))
        checks.equal("mimetype 第一個", first_local_name(rewritten), b"mimetype")
        checks.equal("mimetype 不壓縮", new[0][1] if new else None, zipfile.ZIP_STORED)
        checks.require("資料庫不變", before.tables == environment.snapshot().tables, completed.describe())
        backups = book_backups(environment)
        checks.equal("備份一份（最初的原書檔）", [path.name for path in backups], ["original.epub"])
        if backups:
            checks.equal("備份是原書檔", backups[0].read_bytes(), original)
            checks.equal("備份權限", backups[0].stat().st_mode & 0o777, 0o600)

        shown = environment.kobo("cover", "show", BOOK)
        checks.contains("cover show 列出原書檔備份", shown.stdout, "原書檔備份", shown)
        restored = dry_then_apply(environment, checks, ("cover", "restore", BOOK, "--book-file"))
        checks.exit_code(restored, OK)
        checks.contains("stdout", restored.stdout, "已把書檔換回最初的原書檔", restored)
        checks.equal("還原後與原檔逐位元組相同", book_path(environment).read_bytes(), original)
        again = environment.kobo("cover", "restore", BOOK, "--book-file", "--apply")
        checks.exit_code(again, 3)
        checks.contains("還原過的不再還原", again.stderr, "不是這個工具", again)

    return Case(f"--apply：cover set --book-file 改寫 {label} 的封面，restore --book-file 換回原檔", run)


def protected(name: str, needle: str) -> Case:
    def run(environment: Environment, checks: Checks) -> None:
        book_path(environment).write_bytes(make_epub(EPUB3_OPF, EPUB3_COVER, ((name, b"<protected/>"),)))
        before = environment.snapshot()
        for apply in ((), ("--apply",)):
            completed = environment.kobo("cover", "set", BOOK, cover_image(environment), "--book-file", *apply)
            checks.exit_code(completed, FAILED)
            checks.contains("stderr", completed.stderr, needle, completed)
        checks.unchanged("kobo cover set --book-file（受保護的書）", before, environment.snapshot())

    return Case(f"異常：有 {name} 的書拒絕改寫並說明", run)


def cache_failure_after_book(environment: Environment, checks: Checks) -> None:
    """書檔改好之後快取寫入失敗：結束碼是快取那邊的，訊息註明書檔已改寫、快取沒改"""
    original = make_epub(EPUB3_OPF, EPUB3_COVER)
    book_path(environment).write_bytes(original)
    grid = environment.fixture.volume / fx.cover_cache(BOOK, "N3_LIBRARY_GRID")
    blocker = grid.parent
    blocker.parent.mkdir(parents=True, exist_ok=True)
    if blocker.is_dir():
        for child in blocker.iterdir():
            child.unlink()
        blocker.rmdir()
    blocker.write_bytes(b"not a folder")
    completed = environment.kobo("cover", "set", BOOK, cover_image(environment), "--book-file", "--apply")
    checks.require("失敗", completed.exit_code != OK, completed.describe())
    checks.contains("stderr", completed.stderr, "書檔已改寫", completed)
    checks.contains("stderr", completed.stderr, "封面快取沒有改", completed)
    checks.require("書檔已改", book_path(environment).read_bytes() != original, completed.describe())
    checks.require("stdout 不宣稱做完", "已改寫" not in completed.stdout, completed.describe())


def default_keeps_book(environment: Environment, checks: Checks) -> None:
    original = make_epub(EPUB3_OPF, EPUB3_COVER)
    book_path(environment).write_bytes(original)
    completed = environment.kobo("cover", "set", BOOK, cover_image(environment), "--apply")
    checks.exit_code(completed, OK)
    checks.equal("沒帶 --book-file 時書檔不變", book_path(environment).read_bytes(), original)
    checks.equal("沒有書檔備份", book_backups(environment), [])
    checks.require("不提改寫書檔", "改寫書檔裡的封面" not in completed.stdout, completed.describe())


def restore_without_backup(environment: Environment, checks: Checks) -> None:
    before = volume_only(environment.snapshot())
    completed = environment.kobo("cover", "restore", BOOK, "--book-file", "--apply")
    checks.exit_code(completed, FAILED)
    checks.contains("stderr", completed.stderr, "沒有原書檔的備份", completed)
    checks.equal("Kobo 不變", volume_only(environment.snapshot()), before)


def add_then_restore(opf: str, label: str, properties: str) -> Case:
    """沒宣告封面：新增 OEBPS/cover.jpg、OPF 只多兩行，其他項目不變；還原後逐位元組相同"""

    def run(environment: Environment, checks: Checks) -> None:
        original = make_epub(opf, None)
        book_path(environment).write_bytes(original)
        completed = dry_then_apply(environment, checks, ("cover", "set", BOOK, cover_image(environment), "--book-file"))
        checks.exit_code(completed, OK)
        checks.contains("stdout", completed.stdout, "新增 OEBPS/cover.jpg", completed)
        rewritten = book_path(environment).read_bytes()
        old, new = entries(original), entries(rewritten)
        names = [entry[0] for entry in new]
        checks.equal("原有項目順序不變、封面接在最後", names, [entry[0] for entry in old] + ["OEBPS/cover.jpg"])
        kept = [entry for entry in new if entry[0] not in ("OEBPS/content.opf", "OEBPS/cover.jpg")]
        checks.equal("其他項目不變", kept, [entry for entry in old if entry[0] != "OEBPS/content.opf"])
        new_opf = next((entry[3] for entry in new if entry[0] == "OEBPS/content.opf"), b"").decode()
        old_lines, new_lines = opf.split("\n"), new_opf.split("\n")
        added = [line.strip() for line in new_lines if line not in old_lines]
        expected = [
            '<meta name="cover" content="cover-image"/>',
            f'<item id="cover-image" href="cover.jpg" media-type="image/jpeg"{properties}/>',
        ]
        checks.equal("OPF 只多這兩行", sorted(added), sorted(expected))
        checks.equal("OPF 其餘的行不變", [line for line in new_lines if line.strip() not in expected], old_lines)
        cover = next((entry[3] for entry in new if entry[0] == "OEBPS/cover.jpg"), b"")
        checks.require("新增的封面是 JPEG", cover.startswith(JPEG_START), repr(cover[:8]))
        checks.equal("mimetype 第一個", first_local_name(rewritten), b"mimetype")
        restored = environment.kobo("cover", "restore", BOOK, "--book-file", "--apply")
        checks.exit_code(restored, OK)
        checks.equal("還原後與原檔逐位元組相同", book_path(environment).read_bytes(), original)

    return Case(f"--apply：{label} 沒宣告封面時 cover set --book-file 新增封面，restore 換回原檔", run)


BOOK_COVER_CASES: Final[Sequence[Case]] = (
    add_then_restore(BARE_EPUB3_OPF, "EPUB3", ' properties="cover-image"'),
    add_then_restore(BARE_EPUB2_OPF, "EPUB2", ""),
    rewrite_then_restore(EPUB3_OPF, EPUB3_COVER, PNG_START, "EPUB3（cover-image）"),
    rewrite_then_restore(EPUB2_OPF, EPUB2_COVER, JPEG_START, "EPUB2（meta cover）"),
    protected("META-INF/encryption.xml", "encryption.xml"),
    protected("META-INF/rights.xml", "rights.xml"),
    Case("異常：書檔改好、快取寫入失敗時回報「書檔已改寫、快取沒改」", cache_failure_after_book),
    Case("cover set 沒帶 --book-file 時不改書檔", default_keeps_book),
    Case("異常：cover restore --book-file 沒有備份", restore_without_backup),
)
