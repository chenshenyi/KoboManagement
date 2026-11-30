"""建立假 Kobo（韌體 4.38 結構）：schema.sql 取自真機快照、data.sql 是合成的資料庫內容，這裡補上磁碟上的檔案。

    python3 -I tests/kobo-fixture/fixture.py <目錄>    在 <目錄>/KOBOeReader 建一台假 Kobo（另有 home/、sources/）

黑箱驗證每個案例都呼叫 build() 在新的暫存目錄重建，案例之間不共用狀態。
下面的常數是 data.sql 裡的值，給案例斷言用；改 data.sql 時一起改。
"""

import base64
import io
import sqlite3
import struct
import sys
import zipfile
import zlib
from dataclasses import dataclass
from pathlib import Path
from typing import Final

ENCODING: Final = "utf-8"
HERE: Final = Path(__file__).resolve().parent
SQL_FILES: Final = (HERE / "schema.sql", HERE / "data.sql")
ONBOARD: Final = "file:///mnt/onboard/"
VOLUME_NAME: Final = "KOBOeReader"
DATABASE_RELATIVE: Final = ".kobo/KoboReader.sqlite"
PAGE_SIZE: Final = 1024


def sideloaded(relative: str) -> str:
    return f"{ONBOARD}{relative}"


# 側載書（相對於磁碟根目錄的路徑）
READING_KEPUB: Final = "Books/小說/星河旅人.kepub.epub"
UNSHELVED_IN_FOLDER: Final = "Books/小說/霧港來信.epub"
FINISHED_PDF: Final = "Books/散文/山居筆記.pdf"
RENAMEABLE_PDF: Final = "Books/測試手冊.pdf"
DRIVE_PDF: Final = ".kobo/google_drive/雲端講義.pdf"
DUPLICATE_A: Final = "Books/小說/同名之書.epub"
DUPLICATE_B: Final = "Books/散文/同名之書.epub"
# 「系列」書櫃：自然排序用（數字照數值、英文不分大小寫）
SERIES_BOOKS: Final = tuple(f"Books/系列/{name}.epub" for name in ("第10冊", "第2冊", "Zebra", "apple"))
SIDELOADED_FILES: Final = (
    READING_KEPUB,
    UNSHELVED_IN_FOLDER,
    FINISHED_PDF,
    RENAMEABLE_PDF,
    DRIVE_PDF,
    DUPLICATE_A,
    DUPLICATE_B,
    *SERIES_BOOKS,
)
# 磁碟上有、資料庫沒有：退出 USB 後 Kobo 才會匯入
UNINDEXED_EPUB: Final = "Books/新到的書.epub"

RENAMEABLE_TITLE: Final = "Manual Draft"
RENAMEABLE_CHAPTER: Final = sideloaded(RENAMEABLE_PDF) + "#chapter-1"
STORE_DOWNLOADED: Final = "11111111-1111-4111-8111-111111111111"
STORE_PENDING: Final = "22222222-2222-4222-8222-222222222222"
STORE_DOWNLOADED_TITLE: Final = "書城示範：已下載"
STORE_PENDING_TITLE: Final = "書城示範：未下載"
STORE_PENDING_CHAPTER: Final = f"{STORE_PENDING}!OEBPS!ch1.xhtml"
# volume_tabs.tabId 的預設值（schema.sql）
DEFAULT_TAB_ID: Final = "abcdefff-ffff-ffff-ffff-fffffffffffd"
DRIVE_DOWNLOADED_PATH: Final = "/雲端講義.pdf"
COVER_SUFFIX: Final = " - N3_LIBRARY_FULL.parsed"
PENDING_COVER: Final = f".kobo-images/12/{STORE_PENDING}{COVER_SUFFIX}"
DOWNLOADED_COVER: Final = f".kobo-images/12/{STORE_DOWNLOADED}{COVER_SUFFIX}"
# 側載書的封面快取（cover 子命令）：星河旅人有全螢幕與書庫清單兩種、沒有書庫格狀（換封面時新增、還原時刪掉）
COVER_KINDS: Final = ("N3_FULL", "N3_LIBRARY_FULL", "N3_LIBRARY_GRID")

# macOS 殘留（clean 會刪）、韌體擁有的目錄（任何指令都不能碰）
JUNK_FILES: Final = (
    "Books/小說/._星河旅人.kepub.epub",
    "Books/小說/.DS_Store",
    ".DS_Store",
    ".Trashes/501/刪掉的書.pdf",
    ".Trashes/501/舊講義/第一章.pdf",
    ".Trashes/501/舊講義/第二章.pdf",
    ".Spotlight-V100/Store-V2/index",
)
# device.salt.conf 是韌體的裝置金鑰：裝置快照不複製它
FIRMWARE_FILES: Final = (
    ".kobo/dict/dicthtml-zh.zip",
    ".kobo/iink/conf.json",
    ".kobo/device.salt.conf",
    "fonts/kobo/Placeholder-Regular.ttf",
)
FIRMWARE_DIRS: Final = ("My Notebooks",)

# 受管理的資料夾：自訂字型（fonts/ 第一層）、韌體的字型索引（Kobo 自己重建，任何指令都不能寫）、螢幕保護程式圖片、
# Kobo 的設定檔（readingFontFamily 是目前的閱讀字型；只讀不寫）
FONT_FAMILY: Final = "Fixture Serif"
CUSTOM_FONTS: Final = {
    "fonts/FixtureSerif-Regular.ttf": (FONT_FAMILY, "Regular", 400, False),
    "fonts/FixtureSerif-Bold.ttf": (FONT_FAMILY, "Bold", 700, False),
}
FONTS_DATABASE: Final = ".kobo/fonts.sqlite"
SCREENSAVER_DIR: Final = ".kobo/screensaver"
SCREENSAVER_IMAGE: Final = f"{SCREENSAVER_DIR}/夜空.png"
SCREENSAVER_SIZE: Final = (1264, 1680)
# 黑箱把四個 XDG_* 都蓋掉，指到 HOME 底下的這些資料夾
XDG_FOLDERS: Final = {
    "XDG_CONFIG_HOME": "xdg-config",
    "XDG_DATA_HOME": "xdg-data",
    "XDG_STATE_HOME": "xdg-state",
    "XDG_CACHE_HOME": "xdg-cache",
}
KOBO_CONF: Final = ".kobo/Kobo/Kobo eReader.conf"
# 手寫註解（markups）：真機（韌體 4.38）沒有手寫資料，依研究合成；只有 add_markups() 的案例才加，其他案例的資料不變。
# 雲端講義兩頁手寫：MARKUP_ID 有 .kobo/markups/<BookmarkID>.jpg（頁面截圖）＋.svg（筆跡），MISSING_MARKUP_ID 沒有檔案
MARKUP_BOOK: Final = f"{ONBOARD}.kobo/google_drive/雲端講義.pdf"
MARKUP_ID: Final = "8b0c3f52-1d2e-4c6a-9f00-000000000007"
MISSING_MARKUP_ID: Final = "8b0c3f52-1d2e-4c6a-9f00-000000000008"
MARKUP_IMAGE: Final = f".kobo/markups/{MARKUP_ID}.jpg"
MARKUP_STROKES: Final = f".kobo/markups/{MARKUP_ID}.svg"
MARKUP_SIZE: Final = (60, 80)
# 60×80 的灰階 JPEG（macOS 的 sips 產生，去掉中繼資料）
MARKUP_JPEG: Final = base64.b64decode(
    "/9j/4AAQSkZJRgABAQAASABIAAD/wAALCABQADwBAREA/8QAHwAAAQUBAQEBAQEAAAAAAAAAAAECAwQFBgcICQoL/8QAtRAAAgED"
    "AwIEAwUFBAQAAAF9AQIDAAQRBRIhMUEGE1FhByJxFDKBkaEII0KxwRVS0fAkM2JyggkKFhcYGRolJicoKSo0NTY3ODk6Q0RFRkdI"
    "SUpTVFVWV1hZWmNkZWZnaGlqc3R1dnd4eXqDhIWGh4iJipKTlJWWl5iZmqKjpKWmp6ipqrKztLW2t7i5usLDxMXGx8jJytLT1NXW"
    "19jZ2uHi4+Tl5ufo6erx8vP09fb3+Pn6/9sAQwACAgICAgIDAgIDBQMDAwUGBQUFBQYIBgYGBgYICggICAgICAoKCgoKCgoKDAwM"
    "DAwMDg4ODg4PDw8PDw8PDw8P/90ABAAI/9oACAEBAAA/AP2sooooooor/9D92f7Nsf8AnlR/Ztj/AM8qP7Nsf+eVH9m2P/PKj+zb"
    "H/nlR/Ztj/zyo/s2x/55Uf2bY/8APKv/0f3L/tv/AKZUf23/ANMqP7b/AOmVH9t/9MqP7b/6ZUf23/0yo/tv/plR/bf/AEyr/9L9"
    "uf7Nvf8AnlR/Zt7/AM8qP7Nvf+eVH9m3v/PKj+zb3/nlR/Zt7/zyo/s29/55Uf2be/8APKv/0/3oooooooor/9T9rKKKKKKKK//V"
    "/dn+zbH/AJ5Uf2bY/wDPKj+zbH/nlR/Ztj/zyo/s2x/55Uf2bY/88qP7Nsf+eVH9m2P/ADyr/9b9y/7b/wCmVH9t/wDTKj+2/wDp"
    "lR/bf/TKj+2/+mVH9t/9MqP7b/6ZUf23/wBMq//X/bn+zb3/AJ5Uf2be/wDPKj+zb3/nlR/Zt7/zyo/s29/55Uf2be/88qP7Nvf+"
    "eVH9m3v/ADyr/9D96KKKKKKKK//Z"
)
# 筆跡的座標是頁面的一半，合成時放大兩倍疊上去
MARKUP_SVG: Final = (
    '<svg xmlns="http://www.w3.org/2000/svg" width="30" height="40" viewBox="0 0 30 40">'
    '<polyline points="3,3 27,37" fill="none" stroke="black" stroke-width="2"/></svg>'
)
# 合成的設定檔（不是真機內容）：Qt 的 \x 跳脫、@Variant、@ByteArray、白名單外的鍵、空行，
# 裝置設定（settings）寫入時這些位元組都要原樣保留
KOBO_CONF_TEXT: Final = r"""[General]
lastSyncTime=@Variant(\0\0\0\x10\0%\x8b\xd3\0\0\0\0\0)
[ApplicationPreferences]
AIRPLANE_MODE=false
CurrentLocale=zh-TW
LastSyncTime=@Variant(\0\0\0\x10\0%\x8d\x80\x1I\x97\0\x2)
synthetic\x5ckey=@ByteArray(\0\x1\x2)

[PowerOptions]
AutoOffMinutes=45
AutoSleepMinutes=10
ShowBookCover=false

[Reading]
readingFontFamily=FONT_FAMILY
readingFontSize=12
readingLineHeight=1.3
showProgressBar=true
[FeatureSettings]
note=\x6e2c\x8a66
""".replace("FONT_FAMILY", FONT_FAMILY)
# 要加入的字型與圖片（sources/）：新的家族、跟 Kobo 上同名但內容不同的字型、格式不符與壞掉的字型、
# JPEG 與比螢幕大很多的 PNG（只有檔頭）
SOURCE_FONTS: Final = {
    "FixtureSans-Regular.ttf": ("Fixture Sans", "Regular", 400, False),
    "FixtureSans-BoldItalic.otf": ("Fixture Sans", "Bold Italic", 700, True),
    "FixtureSerif-Regular.ttf": (FONT_FAMILY, "Regular", 450, False),
}
BROKEN_FONT_NAME: Final = "壞掉的字型.ttf"
WOFF_NAME: Final = "網頁字型.woff"
SOURCE_JPEG_NAME: Final = "新月.jpg"
SOURCE_JPEG_SIZE: Final = (1072, 1448)
HUGE_PNG_NAME: Final = "巨大.png"
HUGE_PNG_SIZE: Final = (6000, 8000)
# 換封面用的圖片（真的 PNG，解得開）
SOURCE_COVER_NAME: Final = "新封面.png"
SOURCE_COVER_SIZE: Final = (300, 450)

# 要匯入的檔案：GB18030 簡體、Big5 繁體、三種編碼都解不開的位元組、epub、pdf
SIMPLIFIED_TEXT: Final = (
    "第一章 出发\n\n这是一本简体小说。我们今天去学校，他说时间不多了。\n软件和鼠标都是常用的词，我们一起学习。\n\n"
    "第二章 回来\n\n他们回到家里，发现门是开着的。这个问题没有人能回答。\n"
)
TRADITIONAL_TEXT: Final = (
    "第一章 啟程\n\n這是一本繁體小說。我們今天去學校，他說時間不多了。\n\n"
    "第二章 歸來\n\n他們回到家裡，發現門是開著的。這個問題沒有人能回答。\n"
)
GB18030_NAME: Final = "简体小说.txt"
BIG5_NAME: Final = "繁體故事.txt"
UNDECODABLE_NAME: Final = "亂碼.txt"
UNDECODABLE_BYTES: Final = b"\xff\xfe\xff\xff\x80\x80"
SOURCE_EPUB_NAME: Final = "要匯入的書.epub"
SOURCE_PDF_NAME: Final = "要匯入的文件.pdf"


@dataclass(frozen=True, slots=True)
class Fixture:
    """一個案例的暫存環境"""

    volume: Path
    home: Path
    sources: Path

    @property
    def database(self) -> Path:
        return self.volume / DATABASE_RELATIVE

    @property
    def xdg(self) -> dict[str, str]:
        """四個 XDG_* 都指到 HOME 底下的資料夾（黑箱一律蓋掉，不靠預設值）"""
        return {variable: str(self.home / folder) for variable, folder in XDG_FOLDERS.items()}

    @property
    def backups_root(self) -> Path:
        """備份的根目錄：<XDG_DATA_HOME>/kobo-management/backups（底下是 db、conf、covers、books）"""
        return self.home / XDG_FOLDERS["XDG_DATA_HOME"] / "kobo-management" / "backups"

    @property
    def backups(self) -> Path:
        """資料庫的備份"""
        return self.backups_root / "db"

    @property
    def snapshots(self) -> Path:
        """每次讀取 Kobo 時存的裝置快照：<XDG_DATA_HOME>/kobo-management/snapshots（每台 Kobo 一個資料夾、一次連線一份）"""
        return self.home / XDG_FOLDERS["XDG_DATA_HOME"] / "kobo-management" / "snapshots"

    @property
    def device_snapshots(self) -> Path:
        """假 Kobo 沒有 .kobo/version，快照放在 unknown-device"""
        return self.snapshots / "unknown-device"


def cover_hash(image_id: str) -> int:
    """Qt 的 qHash：逐個 UTF-16 code unit 累加（同 src/covers 的 cover_hash）"""
    data = image_id.encode("utf-16-le")
    value = 0
    for index in range(0, len(data), 2):
        value = (value << 4) + int.from_bytes(data[index : index + 2], "little")
        value ^= (value & 0xF0000000) >> 23
        value &= 0x0FFFFFFF
    return value


def cover_cache(relative: str, kind: str) -> str:
    """側載書（相對路徑）的封面快取檔，相對於磁碟根目錄；data.sql 的 ImageId 是空的，由 ContentID 算出"""
    image_id = sideloaded(relative)
    for character in "/ :.":
        image_id = image_id.replace(character, "_")
    value = cover_hash(image_id)
    return f".kobo-images/{value & 0xFF}/{(value >> 8) & 0xFF}/{image_id} - {kind}.parsed"


READING_COVERS: Final = tuple(cover_cache(READING_KEPUB, kind) for kind in COVER_KINDS[:2])


def write_file(path: Path, data: bytes) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)


def placeholder(relative: str) -> bytes:
    """書檔不需要是真的 epub/pdf；內容各不相同，比對時才分得出來"""
    return f"fixture:{relative}\n".encode(ENCODING)


def epub_bytes(title: str) -> bytes:
    """最小但合法的 EPUB 3（mimetype、container、OPF、一頁內文）；匯入時 kepubify 要真的打得開"""
    container = (
        '<?xml version="1.0"?><container xmlns="urn:oasis:names:tc:opendocument:xmlns:container" version="1.0">'
        '<rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/>'
        "</rootfiles></container>"
    )
    opf = (
        '<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id">'
        f'<metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:identifier id="id">urn:uuid:fixture</dc:identifier>'
        f"<dc:title>{title}</dc:title><dc:language>zh-TW</dc:language></metadata>"
        '<manifest><item id="t" href="text.xhtml" media-type="application/xhtml+xml"/></manifest>'
        '<spine><itemref idref="t"/></spine></package>'
    )
    text = f'<html xmlns="http://www.w3.org/1999/xhtml"><head><title>{title}</title></head><body><p>{title}的內文。</p></body></html>'
    buffer = io.BytesIO()
    with zipfile.ZipFile(buffer, "w") as archive:
        archive.writestr(zipfile.ZipInfo("mimetype"), "application/epub+zip", compress_type=zipfile.ZIP_STORED)
        archive.writestr("META-INF/container.xml", container, compress_type=zipfile.ZIP_DEFLATED)
        archive.writestr("OEBPS/content.opf", opf, compress_type=zipfile.ZIP_DEFLATED)
        archive.writestr("OEBPS/text.xhtml", text, compress_type=zipfile.ZIP_DEFLATED)
    return buffer.getvalue()


def font_bytes(family: str, subfamily: str, weight: int, italic: bool) -> bytes:
    """最小的 TrueType 字型：只有 head、hhea、maxp、name、OS/2（夠讀家族名稱、粗細與斜體，沒有字形）"""
    names = {1: family, 2: subfamily, 4: f"{family} {subfamily}", 6: f"{family}-{subfamily}".replace(" ", "")}
    encoded = [(name_id, text.encode("utf-16-be")) for name_id, text in names.items()]
    records, strings = b"", b""
    for name_id, data in encoded:
        records += struct.pack(">HHHHHH", 3, 1, 0x409, name_id, len(data), len(strings))
        strings += data
    name = struct.pack(">HHH", 0, len(encoded), 6 + 12 * len(encoded)) + records + strings
    selection = (1 if italic else 0) | (32 if weight >= 700 else 0) | (64 if not italic and weight < 700 else 0)
    os2 = struct.pack(
        ">HhHHH10hh10s4I4sHHHhhhHH", 0, 500, weight, 5, 0, *([0] * 10), 0, b"\0" * 10, 0, 0, 0, 0, b"FIXT",
        selection, 32, 126, 800, -200, 0, 1000, 200,
    )
    head = struct.pack(">IIIIHHqqhhhhHHhhh", 0x10000, 0x10000, 0, 0x5F0F3CF5, 0, 1000, 0, 0, 0, -200, 1000, 800,
                       2 if italic else 0, 8, 2, 0, 0)
    hhea = struct.pack(">Ihhh H hhhhhh hhhh h H".replace(" ", ""), 0x10000, 800, -200, 0, 500, *([0] * 6), *([0] * 4), 0, 1)
    maxp = struct.pack(">IH", 0x5000, 1)
    tables = sorted({"OS/2": os2, "head": head, "hhea": hhea, "maxp": maxp, "name": name}.items())
    offset = 12 + 16 * len(tables)
    directory, body = b"", b""
    for tag, data in tables:
        directory += struct.pack(">4sIII", tag.encode("ascii"), 0, offset + len(body), len(data))
        body += data + b"\0" * (-len(data) % 4)
    return struct.pack(">IHHHH", 0x10000, len(tables), 64, 2, 16) + directory + body


def png_chunk(kind: bytes, data: bytes) -> bytes:
    return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))


def png_bytes(width: int, height: int, *, header_only: bool = False) -> bytes:
    """灰階 PNG（全黑）；header_only 時只有檔頭（讀尺寸夠用，省下產生大圖的時間）"""
    header = png_chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 0, 0, 0, 0))
    pixels = b"" if header_only else zlib.compress(b"\0" * ((width + 1) * height))
    return b"\x89PNG\r\n\x1a\n" + header + png_chunk(b"IDAT", pixels) + png_chunk(b"IEND", b"")


def jpeg_bytes(width: int, height: int) -> bytes:
    """只有 SOI、SOF0、EOI 的 JPEG（讀尺寸夠用）"""
    frame = struct.pack(">BHHB", 8, height, width, 1) + bytes([1, 0x11, 0])
    return b"\xff\xd8\xff\xc0" + struct.pack(">H", len(frame) + 2) + frame + b"\xff\xd9"


def create_fonts_database(path: Path) -> None:
    """韌體的字型索引（內容是合成的；比對時只看逐位元組不變）"""
    path.parent.mkdir(parents=True, exist_ok=True)
    connection = sqlite3.connect(path)
    try:
        connection.execute("create table fonts (path text primary key, family text, weight integer)")
        connection.executemany(
            "insert into fonts values (?, ?, ?)",
            [(f"/mnt/onboard/{relative}", family, weight) for relative, (family, _, weight, _) in CUSTOM_FONTS.items()],
        )
        connection.commit()
    finally:
        connection.close()


def create_database(path: Path) -> None:
    """執行 schema.sql 與 data.sql，頁大小與 WAL 模式跟真機一樣（關閉後不留 -wal／-shm）"""
    path.parent.mkdir(parents=True, exist_ok=True)
    connection = sqlite3.connect(path)
    try:
        # 真機快照的頁大小是 1024（SQLite 預設 4096）；要在建任何表之前設
        connection.execute(f"pragma page_size = {PAGE_SIZE}")
        for sql in SQL_FILES:
            connection.executescript(sql.read_text(encoding=ENCODING))
        connection.execute("pragma journal_mode = wal")
    finally:
        connection.close()


def add_markups(fixture: Fixture) -> None:
    """加上兩頁手寫（Bookmark 的 markup 列）與其中一頁的檔案"""
    rows = (
        (MARKUP_ID, f"{MARKUP_BOOK}#page-3", "2026-01-02T08:00:00.000", 0.3),
        (MISSING_MARKUP_ID, f"{MARKUP_BOOK}#page-20", "2026-01-03T08:00:00.000", 0.8),
    )
    connection = sqlite3.connect(fixture.database)
    try:
        with connection:
            connection.executemany(
                "insert into Bookmark (BookmarkID, VolumeID, ContentID, StartContainerPath, StartContainerChildIndex, "
                "StartOffset, EndContainerPath, EndContainerChildIndex, EndOffset, DateCreated, ChapterProgress, Hidden, "
                "Type) values (?, ?, ?, '', 0, 0, '', 0, 0, ?, ?, 'false', 'markup')",
                [(bookmark, MARKUP_BOOK, chapter, created, progress) for bookmark, chapter, created, progress in rows],
            )
    finally:
        connection.close()
    write_file(fixture.volume / MARKUP_IMAGE, MARKUP_JPEG)
    write_file(fixture.volume / MARKUP_STROKES, MARKUP_SVG.encode(ENCODING))


def build(root: Path) -> Fixture:
    """在 root 底下建立 KOBOeReader（假 Kobo）、home（備份會寫進這裡）、sources（要匯入的檔案）"""
    fixture = Fixture(volume=root / VOLUME_NAME, home=root / "home", sources=root / "sources")
    fixture.home.mkdir(parents=True)
    create_database(fixture.database)
    for relative in (*SIDELOADED_FILES, UNINDEXED_EPUB, PENDING_COVER, DOWNLOADED_COVER, *READING_COVERS, *JUNK_FILES, *FIRMWARE_FILES):
        write_file(fixture.volume / relative, placeholder(relative))
    for directory in FIRMWARE_DIRS:
        (fixture.volume / directory).mkdir(parents=True)
    for relative, font in CUSTOM_FONTS.items():
        write_file(fixture.volume / relative, font_bytes(*font))
    create_fonts_database(fixture.volume / FONTS_DATABASE)
    write_file(fixture.volume / SCREENSAVER_IMAGE, png_bytes(*SCREENSAVER_SIZE))
    write_file(fixture.volume / KOBO_CONF, KOBO_CONF_TEXT.encode(ENCODING))
    for name, font in SOURCE_FONTS.items():
        write_file(fixture.sources / name, font_bytes(*font))
    write_file(fixture.sources / BROKEN_FONT_NAME, b"not a font")
    write_file(fixture.sources / WOFF_NAME, b"wOFF")
    write_file(fixture.sources / SOURCE_JPEG_NAME, jpeg_bytes(*SOURCE_JPEG_SIZE))
    write_file(fixture.sources / HUGE_PNG_NAME, png_bytes(*HUGE_PNG_SIZE, header_only=True))
    write_file(fixture.sources / SOURCE_COVER_NAME, png_bytes(*SOURCE_COVER_SIZE))
    write_file(fixture.sources / GB18030_NAME, SIMPLIFIED_TEXT.encode("gb18030"))
    write_file(fixture.sources / BIG5_NAME, TRADITIONAL_TEXT.encode("big5"))
    write_file(fixture.sources / UNDECODABLE_NAME, UNDECODABLE_BYTES)
    write_file(fixture.sources / SOURCE_EPUB_NAME, epub_bytes(Path(SOURCE_EPUB_NAME).stem))
    write_file(fixture.sources / SOURCE_PDF_NAME, placeholder(SOURCE_PDF_NAME))
    return fixture


def main() -> int:
    if len(sys.argv) != 2:
        print("用法：python3 -I tests/kobo-fixture/fixture.py <空目錄或不存在的目錄>", file=sys.stderr)
        return 2
    root = Path(sys.argv[1])
    if root.exists() and any(root.iterdir()):
        print(f"{root} 不是空目錄", file=sys.stderr)
        return 1
    fixture = build(root)
    print(
        f"假 Kobo：{fixture.volume}\n用法：kobo report --volume {fixture.volume}（寫入時請把 HOME 指到 {fixture.home}）"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
